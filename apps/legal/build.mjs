// harkroom.com 의 처리방침·약관·지원 쪽을 dist/ 로 굽는다. 의존성 없이 node 하나로 돈다.
//   node build.mjs  →  dist/{privacy,terms,support}/index.html (en), dist/ko/… (ko), dist/index.html
// 본문은 src/<lang>/<page>.html 조각이고 첫 줄 `<!-- title: … -->` 가 제목이다.
import { mkdirSync, readFileSync, writeFileSync, copyFileSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, 'dist');
// 쪽마다의 시행일 — 그 쪽의 문구를 고칠 때 같이 올린다.
const EFFECTIVE = { privacy: '2026-12-28', terms: '2026-12-03' };
const CONTACT = 'support@harkroom.com';
const PAGES = ['privacy', 'terms', 'support'];
const LANGS = {
  en: { prefix: '', html: 'en', other: 'ko', otherLabel: '한국어', name: 'Harkroom',
        nav: { privacy: 'Privacy', terms: 'Terms', support: 'Support' }, date: (d) => d },
  ko: { prefix: '/ko', html: 'ko', other: 'en', otherLabel: 'English', name: 'Harkroom',
        nav: { privacy: '개인정보 처리방침', terms: '이용약관', support: '지원·문의' },
        date: (d) => { const [y, m, dd] = d.split('-'); return `${y}년 ${+m}월 ${+dd}일`; } },
};

const href = (lang, page) => `${LANGS[lang].prefix}/${page}`;
const esc = (s) => s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function layout(lang, page, title, body) {
  const L = LANGS[lang];
  const nav = PAGES.map((p) => `<a href="${href(lang, p)}"${p === page ? ' aria-current="page"' : ''}>${L.nav[p]}</a>`).join('');
  const otherHref = page ? href(L.other, page) : (LANGS[L.other].prefix || '/');
  return `<!doctype html>
<html lang="${L.html}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)} · Harkroom</title>
<link rel="stylesheet" href="/legal.css">
<link rel="alternate" hreflang="${L.other}" href="${otherHref}">
</head>
<body>
<header><a class="brand" href="${L.prefix || '/'}">Harkroom</a><nav>${nav}</nav><a class="lang" href="${otherHref}" hreflang="${L.other}">${L.otherLabel}</a></header>
<main>
${body}
</main>
<footer>© ${EFFECTIVE.privacy.slice(0, 4)} Harkroom · <a href="mailto:${CONTACT}">${CONTACT}</a></footer>
</body>
</html>
`;
}

function fill(lang, page, text) {
  const dated = EFFECTIVE[page] ? text.replaceAll('{{EFFECTIVE}}', LANGS[lang].date(EFFECTIVE[page])) : text;
  return dated
    .replaceAll('{{CONTACT}}', CONTACT)
    .replaceAll('{{PRIVACY}}', href(lang, 'privacy'))
    .replaceAll('{{TERMS}}', href(lang, 'terms'))
    .replaceAll('{{SUPPORT}}', href(lang, 'support'))
    // `<h2>6. …` 에 id="6" 을 단다 — 지원 쪽이 #6 으로 가리킨다.
    .replace(/<h2>(\d+)\./g, '<h2 id="$1">$1.');
}

function write(path, text) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
}

rmSync(dist, { recursive: true, force: true });
for (const lang of Object.keys(LANGS)) {
  const L = LANGS[lang];
  const items = [];
  for (const page of PAGES) {
    const raw = readFileSync(join(root, 'src', lang, `${page}.html`), 'utf8');
    const m = raw.match(/^<!-- title: (.+?) -->\n/);
    if (!m) throw new Error(`${lang}/${page}: 첫 줄에 title 주석이 없다`);
    const body = fill(lang, page, raw.slice(m[0].length));
    if (/\{\{\w+\}\}/.test(body)) throw new Error(`${lang}/${page}: 채우지 못한 자리표시자`);
    write(join(dist, L.prefix, page, 'index.html'), layout(lang, page, m[1], body));
    items.push(`<li><a href="${href(lang, page)}">${esc(m[1])}</a></li>`);
  }
  const intro = lang === 'ko'
    ? '<h1>Harkroom</h1><p>코딩 에이전트들에게 일을 나눠 맡기고, 허락한 범위 안에서 머지까지 끝내는 팀 작업방.</p>'
    : '<h1>Harkroom</h1><p>The team workspace where you split work across coding agents and take it all the way to merge, within what you allow.</p>';
  write(join(dist, L.prefix, 'index.html'), layout(lang, null, 'Harkroom', `${intro}\n<ul>${items.join('')}</ul>`));
}
copyFileSync(join(root, 'src', 'legal.css'), join(dist, 'legal.css'));
write(join(dist, 'robots.txt'), 'User-agent: *\nAllow: /\n');
console.log('built', dist);
