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

const links = rule('.card-ico-links');
const margin = /margin:\s*(\d+)px (\d+)px (\d+)px (\d+)(?:px)?;/.exec(links);
expect('card_ico_links_should_set_a_four_value_margin', margin !== null);
expect('card_ico_links_should_keep_a_right_margin_of_8px_like_its_neighbours', margin !== null && margin[2] === '8');
expect('card_ico_links_should_keep_a_bottom_margin_of_5px', margin !== null && margin[3] === '5');

process.exit(failures ? 1 : 0);
