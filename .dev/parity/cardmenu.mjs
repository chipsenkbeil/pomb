import { loadPlaywright, readJson, newContext, serverApi } from './lib.mjs';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((a, v, i, all) => (v.startsWith('--') ? [...a, [v.slice(2), all[i + 1]]] : a), []),
);
if (!args.candidate) {
  console.error('usage: node cardmenu.mjs --candidate STATE.json');
  process.exit(2);
}
const state = readJson(args.candidate);
const base = state.base;
const board = state.boards.gm;
const OPEN_TRIES = 40;
const OPEN_POLL_MS = 250;
const LINK_HOLD_MS = 1500;
const TAG_AFTER_LINK_MS = 2000;
const LINK_ANSWER_WAIT_MS = 10000;
const POLL_MS = 150;
const POLL_TRIES = 40;
const failures = [];
const check = (ok, what) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(what);
};
const api = (method, path, body) => serverApi(state, base, method, path, body);

const columns = (await api('GET', `/api/boards/${board}/columns`)).json;
const done = columns.find((c) => c.is_done);
const last = columns[columns.length - 1];
if (columns.length < 3 || !done) {
  console.error('The seed board needs three columns and a done column.');
  process.exit(1);
}
const [first, second] = columns;
const created = [];
const probe = async (column, name) => {
  const res = await api('POST', '/api/tasks', { column_id: column.id, name });
  if (res.json?.id) created.push(res.json.id);
  return { id: res.json?.id, name };
};
const names = ['timer', 'move', 'advanced', 'color', 'epic', 'member', 'late', 'twice', 'fail', 'refuse', 'copy', 'delete', 'wip', 'multi-a', 'multi-b'];
const cards = {};
for (const n of names) cards[n] = await probe(first, `Cardmenu probe ${n}`);
const inDone = await probe(done, 'Cardmenu probe done');
const inLast = last.id === done.id ? inDone : await probe(last, 'Cardmenu probe last');
check(Object.values(cards).concat(inDone, inLast).every((c) => Boolean(c.id)), 'the probe cards are created');

const pw = loadPlaywright();
const browser = await pw.chromium.launch();
const { ctx } = await newContext(browser, state, {}, base);
const page = await ctx.newPage();
const problems = [];
page.on('pageerror', (e) => {
  console.log(`page error: ${e}`);
  problems.push(String(e));
});
page.on('console', (m) => {
  if (m.type() !== 'error' || m.text().startsWith('Failed to load resource')) return;
  console.log(`console error: ${m.text()}`);
  problems.push(m.text());
});
page.on('requestfailed', (r) => console.log(`request failed: ${r.url()} ${r.failure()?.errorText}`));
page.on('response', (r) => {
  if (r.url().includes('/wasm/')) console.log(`response ${r.status()} ${r.url()} ${r.headers()['content-type']}`);
  if (r.url().includes('/move') && r.status() >= 400) {
    r.text().then((text) => console.log(`move refused ${r.status()} ${r.url()} ${text}`), () => {});
  }
});

let release;
const gate = new Promise((resolve) => { release = resolve; });
let heldSeen = false;
await page.route('**/wasm/card_menu_bg.wasm', async (route) => {
  heldSeen = true;
  await gate;
  await route.continue();
});

await page.addInitScript(() => {
  window.epicFetches = 0;
  const realFetch = window.fetch;
  window.fetch = function (input, ...rest) {
    if (String(input?.url ?? input).endsWith('/epics')) window.epicFetches += 1;
    return realFetch.call(this, input, ...rest);
  };
});
let epicGate = null;
let failEpics = false;
await page.route('**/api/boards/*/epics', async (route) => {
  if (epicGate) await epicGate;
  if (failEpics) {
    return route.fulfill({ status: 500, contentType: 'application/json', body: '{"code":"internal","message":"epics unavailable"}' });
  }
  return route.continue();
});
let refuseCreate = false;
await page.route('**/api/tasks', (route) => {
  if (refuseCreate && route.request().method() === 'POST') {
    refuseCreate = false;
    return route.fulfill({ status: 400, contentType: 'application/json', body: '{"code":"invalid_request","message":"epic refused"}' });
  }
  return route.continue();
});
let linkRequests = 0;
let linkAnsweredAt = null;
let linkHoldMs = 0;
const isLinkUrl = (url) => /\/(links|umbrella)$/.test(new URL(url).pathname);
page.on('request', (r) => {
  if (isLinkUrl(r.url())) linkRequests += 1;
});
page.on('response', (r) => {
  if (isLinkUrl(r.url())) linkAnsweredAt = Date.now();
});
await page.route(/\/api\/tasks\/[^/]+\/(links|umbrella)$/, async (route) => {
  if (linkHoldMs) await page.waitForTimeout(linkHoldMs);
  await route.continue().catch(() => {});
});

const cardSel = (id) => `.task-card[data-task-id="${id}"]`;
const shown = (sel) => page.$eval(sel, (e) => !e.hidden).catch(() => false);
const subLabels = () => page.$$eval('#card-ctx-submenu button', (b) => b.map((x) => x.textContent.trim()));
const pollFor = async (fn, tries) => {
  for (let i = 0; i < tries; i++) {
    const v = await fn();
    if (v) return v;
    await page.waitForTimeout(POLL_MS);
  }
  return null;
};
const until = (fn) => pollFor(fn, POLL_TRIES);
const epicShown = () => page.$eval('#card-ctx-submenu', (e) => !e.hidden && e.dataset.for === 'epic').catch(() => false);
const task = async (id) => (await api('GET', `/api/tasks/${id}`)).json;
const load = async () => {
  await page.goto(`${base}/b/${board}`, { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('.task-card');
};
const openMenu = async (id) => {
  for (let i = 0; i < OPEN_TRIES; i++) {
    await page.click(cardSel(id), { button: 'right' });
    if (await page.waitForSelector('#card-ctx-menu:not([hidden])', { timeout: OPEN_POLL_MS }).then(() => true, () => false)) return true;
  }
  return false;
};
const act = (name) => `#card-ctx-menu [data-card-act="${name}"]`;
const markDocument = () => page.evaluate(() => { window.cardmenuMarker = true; });
const placed = async (selector, ready) => {
  await markDocument();
  await page.click(selector);
  const done = await until(ready);
  check(Boolean(done) && (await page.evaluate(() => window.cardmenuMarker === true)), 'the card menu move shows in place, with no reload');
};
const openMove = async (id) => {
  await openMenu(id);
  await page.hover(act('move'));
  await page.waitForSelector('#card-ctx-submenu:not([hidden])');
};
const listIds = (id) => page.$eval(cardSel(id), (c) => [...c.closest('.task-list').querySelectorAll('.task-card')].map((x) => x.dataset.taskId));
const toastText = () => page.$eval('#toast', (e) => (e.hidden ? '' : e.textContent));
const epicFetches = () => page.evaluate(() => window.epicFetches);
const settle = () => page.evaluate(() => new Promise((resolve) => setTimeout(resolve)));
const epicRows = () => page.$$eval('#card-ctx-submenu [data-card-sub="epic"]', (b) => b.map((x) => [x.textContent.trim(), x.disabled, x.getAttribute('aria-checked')]));
const epicByName = async (name) => (await api('GET', `/api/boards/${board}/epics`)).json?.find((e) => e.name === name);
const tagOf = (id) => page.$eval(`${cardSel(id)} .card-epic-tag`, (t) => t.dataset.epicId).catch(() => null);
const newEpic = async (name) => {
  await page.click('#card-ctx-submenu button:text-is("+ New epic…")');
  await page.fill('#card-ctx-submenu .epic-new-input', name);
  await page.press('#card-ctx-submenu .epic-new-input', 'Enter');
};
const holdEpics = () => {
  let letGo;
  epicGate = new Promise((resolve) => { letGo = resolve; });
  return () => {
    epicGate = null;
    letGo();
  };
};

try {
  await load();
  await until(() => heldSeen);
  await page.click(cardSel(cards.timer.id), { button: 'right' });
  check(!(await shown('#card-ctx-menu')), 'a right-click while the module request is held opens nothing');
  release();
  const opened = await openMenu(cards.timer.id);
  check(opened, 'the menu opens once the module has loaded');
  if (!opened) {
    const probe = await page.evaluate(() => import('/static/wasm/card_menu.js').then((m) => Object.keys(m).join(','), (e) => `import failed: ${e}`));
    console.log(`module probe: ${probe}`);
    throw new Error('the card menu never opened');
  }

  const items = await page.$$eval('#card-ctx-menu [data-card-act]', (b) => b.filter((x) => !x.hidden).map((x) => x.dataset.cardAct));
  check(['timer', 'move', 'color', 'make-epic', 'copy-here', 'copy', 'task-url', 'delete'].every((a) => items.includes(a)), 'the menu lists its actions');
  check(!items.includes('grouping-date'), 'Edit grouping date is absent on a card outside the done column');

  await page.hover(act('move'));
  await page.waitForSelector('#card-ctx-submenu:not([hidden])');
  check((await subLabels()).join('|') === 'Move right|Move to top|Move to bottom|Move advanced', 'hovering Move opens its submenu');
  await page.hover(act('color'));
  check(await until(async () => !(await shown('#card-ctx-submenu'))), 'hovering another item closes the Move submenu');
  await page.keyboard.press('Escape');
  check(!(await shown('#card-ctx-menu')) && !(await shown('#card-ctx-submenu')), 'Escape closes the menu');
  await openMenu(cards.timer.id);
  await page.mouse.click(2, 2);
  check(!(await shown('#card-ctx-menu')), 'a click away closes the menu');

  await openMenu(cards.timer.id);
  await page.click(act('timer'));
  const running = await until(async () => (await api('GET', '/api/timer/status')).json?.task_id === cards.timer.id);
  check(Boolean(running) && !(await shown('#card-ctx-menu')), 'Start timer starts the timer on the card and closes the menu');
  await api('POST', '/api/timer/stop', {});

  await openMove(cards.move.id);
  await placed('#card-ctx-submenu [data-card-sub="move-right"]', () => page.$eval(cardSel(cards.move.id), (c) => c.closest('.task-list').dataset.columnId).then((col) => col === second.id, () => false));
  check((await task(cards.move.id)).column_id === second.id, 'Move right moves the card to the next column');

  await openMove(cards.advanced.id);
  await placed('#card-ctx-submenu [data-card-sub="move-bottom"]', async () => {
    const ids = await listIds(cards.advanced.id).catch(() => []);
    return ids.length > 1 && ids[ids.length - 1] === cards.advanced.id;
  });
  const bottom = await listIds(cards.advanced.id);
  check(bottom[bottom.length - 1] === cards.advanced.id, 'Move to bottom puts the card last in its list');
  await openMove(cards.advanced.id);
  await placed('#card-ctx-submenu [data-card-sub="move-top"]', async () => (await listIds(cards.advanced.id).catch(() => []))[0] === cards.advanced.id);
  check((await listIds(cards.advanced.id))[0] === cards.advanced.id, 'Move to top puts the card first in its list');

  await openMove(cards.advanced.id);
  await page.click('#card-ctx-submenu [data-card-sub="move-advanced"]');
  check(await shown('#move-task-dialog'), 'Move advanced opens the Move task dialog');
  await page.evaluate(() => { document.getElementById('move-task-dialog').hidden = true; });

  await openMenu(cards.color.id);
  await page.click(act('color'));
  await page.waitForSelector('#card-ctx-submenu.card-sub--color button');
  const pick = await page.$eval('#card-ctx-submenu button:not(.card-color-current)', (b) => ({ value: b.dataset.colorValue, label: b.textContent.trim() }));
  await page.click('#card-ctx-submenu button:not(.card-color-current)');
  const tinted = await until(() => page.$eval(cardSel(cards.color.id), (c, v) => c.classList.contains(`taskColor-${v}`), pick.value));
  check(Boolean(tinted), 'a Color pick recolors the card');
  await openMenu(cards.color.id);
  await page.click(act('color'));
  await page.waitForSelector('#card-ctx-submenu.card-sub--color button');
  check((await page.$eval('#card-ctx-submenu .card-color-current', (b) => b.textContent.trim())) === pick.label, 'the Color submenu marks the card color');
  await page.keyboard.press('Escape');

  await openMenu(cards.epic.id);
  await markDocument();
  await page.click(act('make-epic'));
  const madeEpic = await until(() => page.$eval(cardSel(cards.epic.id), (c) => c.dataset.kind === 'epic').catch(() => false));
  check(Boolean(madeEpic) && (await page.evaluate(() => window.cardmenuMarker === true)), 'Make it an epic shows the card as an epic in place, with no reload');
  check((await task(cards.epic.id)).kind === 'epic', 'Make it an epic turns the card into an epic');

  await openMenu(cards.member.id);
  await page.click(act('add-to-epic'));
  const epicPick = `#card-ctx-submenu [data-card-sub="epic"][data-epic-id="${cards.epic.id}"]`;
  await page.waitForSelector(epicPick);
  await page.click(epicPick);
  const tagged = await until(() => page.$eval(`${cardSel(cards.member.id)} .card-epic-tag`, (tag) => tag.dataset.epicId).catch(() => null));
  check(tagged === cards.epic.id, 'Add to epic puts the card under the picked epic');

  await openMenu(cards.member.id);
  await page.click(act('add-to-epic'));
  await page.waitForSelector(epicPick);
  const marked = await epicRows();
  check(marked.filter((r) => r[1]).length === 1 && marked.some((r) => r[0] === cards.epic.name && r[1] && r[2] === 'true'), 'the epic submenu disables and checks only the epic the card is in');
  const freshName = 'Cardmenu probe new epic';
  linkAnsweredAt = null;
  linkHoldMs = LINK_HOLD_MS;
  await newEpic(freshName);
  const fresh = await until(() => epicByName(freshName));
  if (fresh) created.push(fresh.id);
  const menuClosed = !(await shown('#card-ctx-menu'));
  const answerDeadline = Date.now() + LINK_ANSWER_WAIT_MS;
  while (linkAnsweredAt === null && Date.now() < answerDeadline) await page.waitForTimeout(POLL_MS);
  linkHoldMs = 0;
  const tagDeadline = (linkAnsweredAt ?? Date.now()) + TAG_AFTER_LINK_MS;
  let moved = false;
  while (!moved && Date.now() < tagDeadline) {
    moved = Boolean(fresh) && (await tagOf(cards.member.id)) === fresh.id;
    if (!moved) await page.waitForTimeout(POLL_MS);
  }
  check(moved && linkAnsweredAt !== null && menuClosed, 'a new epic named in the submenu is created and the card moves under it within 2 seconds of its link answer, with no reload from the script');

  await load();
  await openMenu(cards.late.id);
  await page.click(act('add-to-epic'));
  await page.waitForSelector(epicPick);
  const untagged = await epicRows();
  check(untagged.length > 0 && untagged.every((r) => !r[1] && r[2] !== 'true'), 'the epic submenu of a card in no epic disables and checks nothing');
  await page.keyboard.press('Escape');

  await load();
  const releaseClosed = holdEpics();
  await openMenu(cards.late.id);
  await page.hover(act('add-to-epic'));
  await until(async () => (await epicFetches()) === 1);
  await page.keyboard.press('Escape');
  releaseClosed();
  await page.waitForFunction(() => window.BoardChrome.epicsLoaded);
  await settle();
  check(!(await shown('#card-ctx-menu')) && !(await epicShown()), 'a list arriving after the menu closed opens nothing');

  await load();
  const releaseOther = holdEpics();
  await openMenu(cards.late.id);
  await page.hover(act('add-to-epic'));
  await until(async () => (await epicFetches()) === 1);
  await page.keyboard.press('Escape');
  await page.dispatchEvent(cardSel(cards.twice.id), 'contextmenu');
  await page.waitForSelector('#card-ctx-menu:not([hidden])');
  releaseOther();
  await page.waitForFunction(() => window.BoardChrome.epicsLoaded);
  await settle();
  check(!(await epicShown()), 'a list arriving after the menu reopened on another card opens nothing');
  await page.keyboard.press('Escape');

  await load();
  const releaseLate = holdEpics();
  await openMenu(cards.late.id);
  await page.hover(act('add-to-epic'));
  check(Boolean(await until(async () => (await epicFetches()) === 1)), 'hovering Add to epic asks for the epic list');
  await page.hover(act('copy'));
  releaseLate();
  await page.waitForFunction(() => window.BoardChrome.epicsLoaded);
  await settle();
  check(!(await epicShown()), 'a list arriving after the pointer moved to Copy task opens nothing');

  await load();
  const releaseTwice = holdEpics();
  await openMenu(cards.twice.id);
  await page.hover(act('add-to-epic'));
  await until(async () => (await epicFetches()) === 1);
  await page.dispatchEvent(act('add-to-epic'), 'mouseover');
  await page.dispatchEvent(act('add-to-epic'), 'mouseover');
  await settle();
  check((await epicFetches()) === 1, 'a second hover during one load fetches nothing more');
  releaseTwice();
  await page.waitForSelector('#card-ctx-submenu:not([hidden]) [data-card-sub="epic"]');
  check((await subLabels()).includes(cards.epic.name) && (await epicFetches()) === 1, 'the list that was held opens once it arrives, from the one fetch');
  await page.keyboard.press('Escape');

  await load();
  failEpics = true;
  await openMenu(cards.fail.id);
  await page.hover(act('add-to-epic'));
  const loadToast = await until(async () => (await toastText()).startsWith('Could not load epics.'));
  await settle();
  check(Boolean(loadToast) && !(await epicShown()), 'a failed epic list request toasts Could not load epics and opens no submenu');
  await page.hover(act('copy'));
  await page.hover(act('add-to-epic'));
  await settle();
  check((await epicFetches()) === 1, 'a further hover in that menu fetches nothing');
  const retried = page.waitForResponse((r) => r.url().endsWith('/epics'));
  await page.click(act('add-to-epic'));
  await retried;
  await settle();
  check((await epicFetches()) === 2 && !(await epicShown()), 'a click on Add to epic fetches again, and still opens no submenu while it fails');
  failEpics = false;
  await page.keyboard.press('Escape');
  await openMenu(cards.fail.id);
  await page.hover(act('add-to-epic'));
  await page.waitForSelector('#card-ctx-submenu:not([hidden]) [data-card-sub="epic"]');
  check((await epicFetches()) === 3, 'opening the menu again lets a hover fetch the list');
  await page.keyboard.press('Escape');

  await load();
  await openMenu(cards.refuse.id);
  await page.click(act('add-to-epic'));
  await page.waitForSelector('#card-ctx-submenu [data-card-sub="epic"]');
  const linksBefore = linkRequests;
  refuseCreate = true;
  await newEpic('Cardmenu refused epic');
  const refused = await until(async () => (await toastText()).includes('Could not create the epic.'));
  check(Boolean(refused) && linkRequests === linksBefore && (await tagOf(cards.refuse.id)) === null && !(await epicByName('Cardmenu refused epic')), 'a refused new epic toasts Could not create the epic and links the card to nothing');

  await openMenu(cards.copy.id);
  const copyName = `${cards.copy.name} (copy)`;
  await placed(act('copy-here'), () => page.$(`.task-card[data-task-name="${copyName}"]`));
  const copyId = await page.$eval(`.task-card[data-task-name="${copyName}"]`, (c) => c.dataset.taskId).catch(() => null);
  if (copyId) created.push(copyId);
  check(Boolean(copyId), 'Copy here adds a copy of the card');
  await openMenu(cards.copy.id);
  await page.click(act('copy'));
  await page.waitForSelector('#copy-task-dialog:not([hidden])');
  check((await page.inputValue('#cp-name')) === copyName, 'Copy task opens the dialog with the copy name');
  await page.evaluate(() => { document.getElementById('copy-task-dialog').hidden = true; });
  await openMenu(cards.copy.id);
  await page.click(act('task-url'));
  check(Boolean(await until(async () => (await toastText()).includes(`#task-${cards.copy.id}`) || (await toastText()).includes('Task URL copied'))), 'Task URL copies the address and shows a note');

  await openMenu(inDone.id);
  check(await shown(act('grouping-date')), 'Edit grouping date shows on a done-column card');
  const doneLabels = async () => { await page.hover(act('move')); await page.waitForSelector('#card-ctx-submenu:not([hidden])'); return (await subLabels()).join('|'); };
  check((await doneLabels()) === 'Move advanced', 'a done-column card has no Move right, top or bottom');
  await page.click(act('grouping-date'));
  check(await shown('#grouping-date-dialog'), 'Edit grouping date opens its dialog');
  await page.evaluate(() => { document.getElementById('grouping-date-dialog').hidden = true; });
  if (last.id !== done.id) {
    await openMenu(inLast.id);
    const labels = await doneLabels();
    check(!labels.includes('Move right') && labels.includes('Move to top'), 'Move right is absent in the last column');
  }

  await openMenu(cards.delete.id);
  await page.click(act('delete'));
  check((await page.textContent('#confirm-message')).startsWith(`Delete "${cards.delete.name}"`), 'Delete asks to confirm');
  await page.click('#confirm-ok');
  check(Boolean(await until(async () => !(await page.$(cardSel(cards.delete.id))))), 'a confirmed Delete removes the card');

  await page.click(cardSel(cards['multi-a'].id), { modifiers: ['Control'] });
  await page.click(cardSel(cards['multi-b'].id), { modifiers: ['Control'] });
  await page.click(cardSel(cards['multi-a'].id), { button: 'right' });
  check((await shown('#bulk-ctx-menu')) && !(await shown('#card-ctx-menu')), 'a multi-card selection gets the bulk menu');
  await page.keyboard.press('Escape');

  const mode = await api('PUT', `/api/boards/${board}/limit-mode`, { limit_mode: 'refuse' });
  await load();
  const fill = await page.$$eval(`.task-list[data-column-id="${second.id}"] .task-card`, (c) => c.length);
  const limit = await api('PATCH', `/api/columns/${second.id}`, { wip_limit: Math.max(fill, 1) });
  console.log(`limit setup: mode ${mode.status}, limit ${limit.status} for ${Math.max(fill, 1)} on a column showing ${fill}`);
  await openMove(cards.wip.id);
  await page.click('#card-ctx-submenu [data-card-sub="move-right"]');
  await page.waitForSelector('#wip-dialog:not([hidden])');
  check((await page.textContent('#wip-title')).includes('is full'), 'Move right into a full column shows the WIP dialog');
  await placed('#wip-force', () => page.$eval(cardSel(cards.wip.id), (c) => c.closest('.task-list').dataset.columnId).then((col) => col === second.id, () => false));
  check((await task(cards.wip.id)).column_id === second.id, 'Move anyway moves the card past the limit');
} finally {
  await api('PATCH', `/api/columns/${second.id}`, { wip_limit: null });
  await api('PUT', `/api/boards/${board}/limit-mode`, { limit_mode: 'warn' });
  for (const id of created) await api('DELETE', `/api/tasks/${id}`);
}

check(problems.length === 0, `no page or console errors${problems.length ? `: ${problems[0]}` : ''}`);
await browser.close();
process.exit(failures.length ? 1 : 0);
