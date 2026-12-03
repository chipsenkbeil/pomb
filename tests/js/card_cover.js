const fs = require('fs');
const path = require('path');
const css = fs.readFileSync(path.join(path.dirname(process.argv[2]), 'style.css'), 'utf8');

const rule = (selector) => {
  const at = css.indexOf('\n' + selector + ' {');
  if (at < 0) return '';
  return css.slice(at, css.indexOf('}', at));
};

let failures = 0;
const expect = (name, ok) => {
  if (!ok) failures++;
  console.log((ok ? 'PASS ' : 'FAIL ') + name);
};

const cover = rule('.task-card .card-cover');
expect('card_cover_should_reserve_its_box_before_the_image_loads', /aspect-ratio: 16 \/ 9;/.test(cover));
expect('card_cover_should_keep_the_cover_crop', /width: 100%;/.test(cover) && /object-fit: cover;/.test(cover));

process.exit(failures ? 1 : 0);
