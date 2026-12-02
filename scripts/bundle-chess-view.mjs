// 把视图打成一个自包含的 index.html：样式和脚本全部内联。
//
// 为什么内联：视图跑在 sandbox="allow-scripts" 的 iframe 里，文档是 opaque
// origin，CSP 的 'self' 在这种文档上并不可靠；而宿主给的策略明确允许
// 'unsafe-inline'。所以唯一稳的加载方式就是把 CSS/JS 写进文档本身。
//
// 源文件仍然是 dist/*.js（测试直接 import），这个脚本只做一次机械拼接：
//   1. 去掉 engine.js / bridge.js 的 `export `；
//   2. 去掉 app.js 的两行 import，并把 `E.` 命名空间前缀抹掉；
//   3. 填进 index.template.html 的占位符。
//
// 用法：node scripts/bundle-chess-view.mjs
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const here = path.dirname(fileURLToPath(import.meta.url));
const dist = path.resolve(here, '..', 'c-chat/plugins/cc.chess/dist');
const read = (f) => readFile(path.join(dist, f), 'utf8');

const stripExports = (src) => src.replace(/^export\s+(?=(const|function|class)\b)/gm, '');

const engine = stripExports(await read('engine.js'));
const bridge = stripExports(await read('bridge.js'));

let app = await read('app.js');
app = app
  .replace(/^import .*?;\s*$/gm, '')
  .replace(/\bE\./g, '')
  .replace(/^\s*void boot\(\);\s*$/m, 'void boot();');

const template = await read('index.template.html');
const style = await read('style.css');

const script = [
  '/* cc.chess view — 由 scripts/bundle-chess-view.mjs 从 dist/*.js 生成，别手改。 */',
  '(function () {',
  engine,
  bridge,
  app,
  '})();',
].join('\n');

// 脚本里若出现 </script> 会把文档提前截断；这里只有一个来源（我们自己），仍做个兜底。
const safeScript = script.replace(/<\/script>/gi, '<\\/script>');

const html = template
  .replace('/*__STYLE__*/', () => style)
  .replace('/*__SCRIPT__*/', () => safeScript);

await writeFile(path.join(dist, 'index.html'), html, 'utf8');
console.log('wrote', path.join(dist, 'index.html'), html.length, 'bytes');
