import { readFileSync } from 'node:fs';
import { loadPlaywright, readJson, newContext } from './lib.mjs';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((a, v, i, all) => (v.startsWith('--') ? [...a, [v.slice(2), all[i + 1]]] : a), []),
);
if (!args.candidate) {
  console.error('usage: node chartexport.mjs --candidate STATE.json');
  process.exit(2);
}
const state = readJson(args.candidate);
const base = state.base;
const board = state.boards.gm;
const CHART = '#throughput-chart';
const EXPORT_BUTTON = '[data-rt="export"]';
const PDF_ITEM = '[data-export="pdf"]';
const DOWNLOAD_WAIT_MS = 20000;
const PNG_SCALE = 2;
const NEAR_WHITE_LUMA = 240;
const LOWER_SHARE = 0.019;
const UPPER_SHARE = 0.0506;
const failures = [];
const check = (ok, what) => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`);
  if (!ok) failures.push(what);
};
const percent = (share) => share.toFixed(4);

const pw = loadPlaywright();
const browser = await pw.chromium.launch();
const problems = [];

const freshPage = async () => {
  const { ctx } = await newContext(browser, state, {}, base);
  const page = await ctx.newPage();
  page.on('pageerror', (e) => {
    console.log(`page error: ${e}`);
    problems.push(String(e));
  });
  await page.goto(`${base}/b/${board}/throughput`, { waitUntil: 'load' });
  try {
    await page.waitForSelector(`${CHART} svg > *`, { state: 'attached' });
    await page.waitForSelector(EXPORT_BUTTON);
  } catch (e) {
    const seen = await page.evaluate((chart) => ({
      url: location.href,
      chart: document.querySelector(chart)?.innerHTML.slice(0, 200) ?? null,
      tools: document.querySelector('#report-tools')?.innerHTML.slice(0, 200) ?? null,
      status: document.querySelector('#throughput-status')?.textContent ?? null,
    }), CHART);
    console.log(`page state: ${JSON.stringify(seen)}`);
    throw e;
  }
  return { ctx, page };
};

const pristine = (page) => page.evaluate(
  (chart) => /\[native code\]/.test(Function.prototype.toString.call(CanvasRenderingContext2D.prototype.drawImage))
    && document.querySelectorAll(`${chart} svg > *`).length > 0,
  CHART,
);

const CONTROLS = {
  blank: (chart) => {
    document.querySelector(`${chart} svg`).replaceChildren();
  },
  dark: () => {
    CanvasRenderingContext2D.prototype.drawImage = function () {};
  },
  corner: () => {
    const native = CanvasRenderingContext2D.prototype.drawImage;
    CanvasRenderingContext2D.prototype.drawImage = function (image) {
      return native.call(this, image, 0, 0);
    };
  },
};

const parsePdf = (bytes) => {
  const text = bytes.toString('latin1');
  const image = /\/Width (\d+) \/Height (\d+) [^>]*\/Filter \/DCTDecode \/Length (\d+) >>\nstream\n/.exec(text);
  const jpeg = image ? bytes.subarray(image.index + image[0].length, image.index + image[0].length + Number(image[3])) : Buffer.alloc(0);
  return {
    header: text.startsWith('%PDF-1.4'),
    title: text.includes('(Throughput) Tj'),
    images: text.split('/DCTDecode').length - 1,
    width: image ? Number(image[1]) : 0,
    height: image ? Number(image[2]) : 0,
    jpeg,
    jpegStart: jpeg.length > 1 && jpeg[0] === 0xff && jpeg[1] === 0xd8,
    jpegEnd: jpeg.length > 1 && jpeg[jpeg.length - 2] === 0xff && jpeg[jpeg.length - 1] === 0xd9,
  };
};

const exportPdf = async (control) => {
  const { ctx, page } = await freshPage();
  try {
    const clean = await pristine(page);
    const box = await page.$eval(`${CHART} svg`, (svg) => ({ width: svg.viewBox.baseVal.width, height: svg.viewBox.baseVal.height }));
    if (control) await page.evaluate(CONTROLS[control], CHART);
    const [download] = await Promise.all([
      page.waitForEvent('download', { timeout: DOWNLOAD_WAIT_MS }),
      (async () => {
        await page.click(EXPORT_BUTTON);
        await page.click(PDF_ITEM);
      })(),
    ]);
    const bytes = readFileSync(await download.path());
    return { clean, box, name: download.suggestedFilename(), pdf: parsePdf(bytes) };
  } finally {
    await ctx.close();
  }
};

const { ctx: decoderCtx } = await newContext(browser, state, {}, base);
const decoder = await decoderCtx.newPage();
await decoder.goto('about:blank');
const darkShare = (jpeg) => decoder.evaluate(
  async ([b64, nearWhite]) => {
    const bin = atob(b64);
    const raw = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) raw[i] = bin.charCodeAt(i);
    const bitmap = await createImageBitmap(new Blob([raw], { type: 'image/jpeg' }));
    const canvas = document.createElement('canvas');
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const context = canvas.getContext('2d');
    context.drawImage(bitmap, 0, 0);
    const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
    let dark = 0;
    for (let i = 0; i < data.length; i += 4) {
      if (0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2] < nearWhite) dark += 1;
    }
    return { width: canvas.width, height: canvas.height, share: dark / (canvas.width * canvas.height) };
  },
  [jpeg.toString('base64'), NEAR_WHITE_LUMA],
);

try {
  const real = await exportPdf(null);
  check(real.clean, 'the real export page starts with the native drawImage and a chart svg with children');
  check(real.name === 'throughput.pdf', `the download is named throughput.pdf (${real.name})`);
  check(real.pdf.header, 'the file starts with %PDF-1.4');
  check(real.pdf.title, 'the page holds the title (Throughput) Tj');
  check(real.pdf.images === 1, `the file holds one /DCTDecode image (${real.pdf.images})`);
  check(real.pdf.jpegStart && real.pdf.jpegEnd, `the image stream cut at its /Length starts with FF D8 and ends with FF D9 (${real.pdf.jpeg.length} bytes)`);
  const decoded = await darkShare(real.pdf.jpeg);
  check(
    decoded.width === real.pdf.width && decoded.height === real.pdf.height
      && decoded.width === real.box.width * PNG_SCALE && decoded.height === real.box.height * PNG_SCALE,
    `the decoded JPEG is ${decoded.width}x${decoded.height}, the PDF says ${real.pdf.width}x${real.pdf.height}, twice the viewBox is ${real.box.width * PNG_SCALE}x${real.box.height * PNG_SCALE}`,
  );
  check(
    decoded.share > LOWER_SHARE && decoded.share < UPPER_SHARE,
    `the dark share ${percent(decoded.share)} lies between ${percent(LOWER_SHARE)} and ${percent(UPPER_SHARE)}`,
  );

  for (const control of Object.keys(CONTROLS)) {
    const run = await exportPdf(control);
    const shown = await darkShare(run.pdf.jpeg);
    check(run.clean, `the ${control} control page starts with the native drawImage and a chart svg with children`);
    check(
      run.pdf.images === 1 && run.pdf.jpegStart && run.pdf.jpegEnd,
      `the ${control} control still saves one well-formed JPEG image`,
    );
    check(
      shown.share <= LOWER_SHARE || shown.share >= UPPER_SHARE,
      `the image test rejects the ${control} control, dark share ${percent(shown.share)} outside ${percent(LOWER_SHARE)} to ${percent(UPPER_SHARE)}`,
    );
  }
} catch (e) {
  check(false, `the export run failed: ${String(e.message || e).split('\n')[0]}`);
}

check(problems.length === 0, `no page errors${problems.length ? `: ${problems[0]}` : ''}`);
await browser.close();
process.exit(failures.length ? 1 : 0);
