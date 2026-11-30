// Run a web export (tools/port/web_export.py) in Chrome without a window, and save what its canvas shows.
//
//   node tools/port/tests/web.mjs build/web-export/black-moon build/web-test [name=value ...]
//
// It serves the export's folder on a local port, starts a headless Chrome on a profile of its own, opens
// index.html there and follows the run (window.__soal), and ends when the game does, when it fails or after
// the wanted frames. The settings, all with a default:
//   frames=600        frames to show before stopping
//   every=0           save the canvas every so many shown frames (the last one is always saved)
//   renderer=webgl2   or software, the port's own rasterizer
//   timeout=180       seconds to wait at most
//   url=              the address of the export when something else serves it (the editor's Export and
//                     Run); the folder is then not served from here
//   SOAL_...=...      any setting of the port, such as SOAL_PAD=900-13000/40:A to press A through a dialogue
// The output folder gets final.png, shown-NNNNNN.png, port.log (the port's last lines) and console.log.
// The last line printed is the page's report with the mean milliseconds of work per frame; the exit status
// is 0 when the run reached its frames or the game ended by itself, without waiting for a file that the
// export lacks ("waiting" in the report).
// CHROME names the browser's program when it is not Google Chrome in its usual place.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [folder, out, ...pairs] = process.argv.slice(2);
if (!folder || !out) {
  console.error('usage: node tools/port/tests/web.mjs EXPORT_FOLDER OUT_FOLDER [name=value ...]');
  process.exit(2);
}
const given = Object.fromEntries(pairs.map((pair) => [pair.slice(0, pair.indexOf('=')), pair.slice(pair.indexOf('=') + 1)]));
const frames = Number(given.frames ?? 600), every = Number(given.every ?? 0), timeout = Number(given.timeout ?? 180);
const chrome = process.env.CHROME ?? {
  darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  win32: 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
}[process.platform] ?? 'google-chrome';
fs.mkdirSync(out, { recursive: true });

// the export's folder over HTTP: the page fetches its files, which a file: page may not
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm' };
const root = path.resolve(folder);
const server = http.createServer((request, response) => {
  const name = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
  const file = path.join(root, name === '/' ? 'index.html' : name);
  if (!file.startsWith(root + path.sep)) return response.writeHead(403).end(); // an encoded ../ in the name
  fs.stat(file, (error, stat) => {
    if (error || !stat.isFile()) return response.writeHead(404).end();
    response.writeHead(200, { 'Content-Type': TYPES[path.extname(file)] ?? 'application/octet-stream', 'Content-Length': stat.size, 'Cache-Control': 'no-store' });
    fs.createReadStream(file).pipe(response);
  });
});
if (!given.url) await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const origin = given.url ? given.url.replace(/\/$/, '') : `http://127.0.0.1:${server.address().port}`;

// a headless Chrome of its own; it prints the address of its DevTools socket
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'soal-web-'));
const browser = spawn(chrome, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run',
  '--no-default-browser-check', '--disable-extensions', '--mute-audio', '--autoplay-policy=no-user-gesture-required', '--window-size=1000,800', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
let finished = false;
const finish = (status) => {
  if (finished) return; // the socket closes when the browser is killed
  finished = true;
  browser.kill();
  server.close();
  fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  process.exit(status);
};
const socketAddress = await new Promise((resolve) => {
  let text = '';
  browser.stderr.on('data', (chunk) => {
    const match = /DevTools listening on (ws:\/\/\S+)/.exec((text += chunk));
    if (match) resolve(match[1]);
  });
  browser.on('exit', () => resolve(null));
});
if (!socketAddress) {
  console.error(`web test: ${chrome} did not start`);
  finish(2);
}

// the DevTools protocol, flat: one socket for the browser and the page's session
const socket = new WebSocket(socketAddress);
await new Promise((resolve, reject) => ((socket.onopen = resolve), (socket.onerror = reject)));
let serial = 0;
const waiting = new Map(), consoleLines = [];
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && waiting.has(message.id)) waiting.get(message.id)(message), waiting.delete(message.id);
  else if (message.method === 'Runtime.consoleAPICalled') consoleLines.push(message.params.args.map((a) => a.value ?? a.description ?? '').join(' '));
  else if (message.method === 'Runtime.exceptionThrown') consoleLines.push('EXCEPTION ' + (message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text));
  else if (message.method === 'Log.entryAdded') consoleLines.push('LOG ' + message.params.entry.text);
};
socket.onclose = () => {
  console.error('web test: the browser closed its DevTools socket');
  finish(2);
};
const send = (method, params = {}, sessionId) => new Promise((resolve) => {
  waiting.set(++serial, resolve);
  socket.send(JSON.stringify({ id: serial, method, params, sessionId }));
});
const { targetId } = (await send('Target.createTarget', { url: 'about:blank' })).result;
const { sessionId } = (await send('Target.attachToTarget', { targetId, flatten: true })).result;
const page = (method, params) => send(method, params, sessionId);
const evaluate = async (expression) => (await page('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })).result?.result?.value;
await page('Runtime.enable'), await page('Log.enable'), await page('Page.enable');

const query = new URLSearchParams({ auto: '', mute: '', frames: String(frames), renderer: given.renderer ?? 'webgl2' });
for (const [name, value] of Object.entries(given)) if (name.startsWith('SOAL_')) query.set(name, value);
if (given.record) query.set('record', '');
if (given.sound) query.delete('mute'); // the page's audio context runs (Chrome itself is muted): its clock paces the sound
await page('Page.navigate', { url: `${origin}/index.html?${query}` });

const capture = async (name) => {
  const data = await evaluate(`document.getElementById('screen').toDataURL('image/png')`);
  if (data) fs.writeFileSync(path.join(out, `${name}.png`), Buffer.from(data.split(',')[1], 'base64'));
};
// tap=Enter, tap=Space or tap=Pointer: that key, or a click on the picture, every 0.8 s, as a player gives it
if (given.tap) {
  const down = given.tap === 'Pointer' ? `document.getElementById('screen').dispatchEvent(new PointerEvent('pointerdown', { button: 0 }))` : `window.dispatchEvent(new KeyboardEvent('keydown', { code: '${given.tap}' }))`;
  const up = given.tap === 'Pointer' ? `document.getElementById('screen').dispatchEvent(new PointerEvent('pointerup', { button: 0 }))` : `window.dispatchEvent(new KeyboardEvent('keyup', { code: '${given.tap}' }))`;
  await evaluate(`setInterval(() => { ${down}; setTimeout(() => { ${up}; }, 120); }, 800)`);
}
const started = Date.now();
let report = null, captured = 0, last = '';
while ((Date.now() - started) / 1000 < timeout) {
  await new Promise((resolve) => setTimeout(resolve, 250));
  const text = await evaluate(`window.__soal && JSON.stringify({ phase: __soal.phase, shown: __soal.shown, work: __soal.work, error: __soal.error, exit: __soal.exit, waiting: __soal.waiting })`);
  if (!text) continue;
  report = JSON.parse(text);
  const line = `${report.phase} ${Math.floor(report.shown / 300) * 300}`;
  if (line !== last) console.log(`${((Date.now() - started) / 1000).toFixed(1)} s: ${report.phase}, ${report.shown} frames shown`), (last = line);
  if (every && report.shown >= (captured + 1) * every) {
    captured = Math.floor(report.shown / every);
    await capture(`shown-${String(captured * every).padStart(6, '0')}`);
  }
  if (report.phase === 'failed' || report.phase === 'ended' || report.shown >= frames) break;
}
await capture('final');
fs.writeFileSync(path.join(out, 'port.log'), JSON.parse((await evaluate(`JSON.stringify(window.__soal ? __soal.lines : [])`)) ?? '[]').join('\n'));
fs.writeFileSync(path.join(out, 'console.log'), consoleLines.join('\n'));
// the sound queue: blocks played and dropped, and where it ran dry ([frame, milliseconds of silence])
const sound = JSON.parse((await evaluate(`JSON.stringify(window.__soal && __soal.sound ? __soal.sound : null)`)) ?? 'null');
if (sound) fs.writeFileSync(path.join(out, 'sound.json'), JSON.stringify(sound));
// record=1: what the page played, as heard.wav (32 kHz, 16 bits, stereo)
if (given.record) {
  const blocks = Number(await evaluate(`__soal.heard ? __soal.heard.length : 0`));
  const parts = [];
  for (let from = 0; from < blocks; from += 2000) {
    const text = await evaluate(`(() => { const part = __soal.heard.slice(${from}, ${from + 2000}); const all = new Int16Array(part.reduce((n, b) => n + b.length, 0)); let at = 0; for (const b of part) all.set(b, at), (at += b.length); const bytes = new Uint8Array(all.buffer); let out = ''; for (let k = 0; k < bytes.length; k += 32768) out += String.fromCharCode(...bytes.subarray(k, k + 32768)); return btoa(out); })()`);
    parts.push(Buffer.from(text ?? '', 'base64'));
  }
  const data = Buffer.concat(parts), header = Buffer.alloc(44);
  header.write('RIFF', 0), header.writeUInt32LE(36 + data.length, 4), header.write('WAVEfmt ', 8), header.writeUInt32LE(16, 16);
  header.writeUInt16LE(1, 20), header.writeUInt16LE(2, 22), header.writeUInt32LE(32000, 24), header.writeUInt32LE(128000, 28);
  header.writeUInt16LE(4, 32), header.writeUInt16LE(16, 34), header.write('data', 36), header.writeUInt32LE(data.length, 40);
  fs.writeFileSync(path.join(out, 'heard.wav'), Buffer.concat([header, data]));
}
const reached = report && !report.error && !report.waiting && (report.phase === 'ended' || report.shown >= frames);
if (report) report.millisecondsPerFrame = report.shown ? Number((report.work / report.shown).toFixed(2)) : null;
if (report && sound) report.sound = { blocks: sound.blocks, dropped: sound.dropped, gaps: sound.gaps.length, silence: sound.gaps.reduce((sum, gap) => sum + gap[1], 0) };
console.log(JSON.stringify(report), `after ${((Date.now() - started) / 1000).toFixed(1)} s`);
finish(reached ? 0 : 1);
