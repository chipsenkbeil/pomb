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
const RELOAD_WAIT_MS = 15000;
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
const names = ['timer', 'move', 'advanced', 'color', 'epic', 'member', 'copy', 'delete', 'wip', 'multi-a', 'multi-b'];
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

const cardSel = (id) => `.task-card[data-task-id="${id}"]`;
const shown = (sel) => page.$eval(sel, (e) => !e.hidden).catch(() => false);
const subLabels = () => page.$$eval('#card-ctx-submenu button', (b) => b.map((x) => x.textContent.trim()));
const until = async (fn) => {
  for (let i = 0; i < POLL_TRIES; i++) {
    const v = await fn();
    if (v) return v;
    await page.waitForTimeout(POLL_MS);
  }
  return null;
};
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
const reloading = async (selector) => {
  await markDocument();
  await page.click(selector);
  await page.waitForFunction(() => !window.cardmenuMarker, null, { timeout: RELOAD_WAIT_MS });
  await page.waitForLoadState('load');
  await page.waitForSelector('.task-card');
};
const openMove = async (id) => {
  await openMenu(id);
  await page.hover(act('move'));
  await page.waitForSelector('#card-ctx-submenu:not([hidden])');
};
const listIds = (id) => page.$eval(cardSel(id), (c) => [...c.closest('.task-list').querySelectorAll('.task-card')].map((x) => x.dataset.taskId));
const toastText = () => page.$eval('#toast', (e) => (e.hidden ? '' : e.textContent));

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
  await reloading('#card-ctx-submenu [data-card-sub="move-right"]');
  check((await task(cards.move.id)).column_id === second.id, 'Move right moves the card to the next column');

  await openMove(cards.advanced.id);
  await reloading('#card-ctx-submenu [data-card-sub="move-bottom"]');
  const bottom = await listIds(cards.advanced.id);
  check(bottom[bottom.length - 1] === cards.advanced.id, 'Move to bottom puts the card last in its list');
  await openMove(cards.advanced.id);
  await reloading('#card-ctx-submenu [data-card-sub="move-top"]');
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
  await reloading(act('make-epic'));
  check((await task(cards.epic.id)).kind === 'epic', 'Make it an epic turns the card into an epic');

  await openMenu(cards.member.id);
  await page.click(act('add-to-epic'));
  const epicPick = `#card-ctx-submenu [data-card-sub="epic"][data-epic-id="${cards.epic.id}"]`;
  await page.waitForSelector(epicPick);
  await page.click(epicPick);
  const tagged = await until(() => page.$eval(`${cardSel(cards.member.id)} .card-epic-tag`, (tag) => tag.dataset.epicId).catch(() => null));
  check(tagged === cards.epic.id, 'Add to epic puts the card under the picked epic');

  await openMenu(cards.copy.id);
  await reloading(act('copy-here'));
  const copyName = `${cards.copy.name} (copy)`;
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
  await reloading('#wip-force');
  check((await task(cards.wip.id)).column_id === second.id, 'Move anyway moves the card past the limit');
} finally {
  await api('PATCH', `/api/columns/${second.id}`, { wip_limit: null });
  await api('PUT', `/api/boards/${board}/limit-mode`, { limit_mode: 'warn' });
  for (const id of created) await api('DELETE', `/api/tasks/${id}`);
}

check(problems.length === 0, `no page or console errors${problems.length ? `: ${problems[0]}` : ''}`);
await browser.close();
process.exit(failures.length ? 1 : 0);
