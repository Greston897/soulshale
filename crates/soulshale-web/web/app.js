// The page: starts and stops the server, shows its console, exports and imports the server
// folder. The server's files are in the origin private file system under `soulshale/`.

import { startServer } from './host.js';
import { unzip, zip } from './zip.js';

const $ = (id) => document.getElementById(id);
const ROOT = 'soulshale';
const SERVER = 'server';
const params = new URLSearchParams(location.search);
// The relay's captcha page and its state (served by its gateway).
const CAPTCHA = (params.get('captcha') ?? 'https://tunnel.soulshale.org:25581').replace(/\/$/, '');
let server = null;

function print(text) {
  const out = $('console');
  const atEnd = out.scrollTop + out.clientHeight >= out.scrollHeight - 4;
  out.append(text);
  if (out.textContent.length > 400000) out.textContent = out.textContent.slice(-300000);
  if (atEnd) out.scrollTop = out.scrollHeight;
}

function problem() {
  if (!globalThis.crossOriginIsolated) {
    return 'This page needs cross-origin isolation (the headers Cross-Origin-Opener-Policy: same-origin and Cross-Origin-Embedder-Policy: require-corp) for the server\'s threads.';
  }
  if (!navigator.storage || !navigator.storage.getDirectory) {
    return 'This browser has no origin private file system, where the server keeps its files.';
  }
  return null;
}

function running(on) {
  $('start').disabled = on || !$('eula').checked;
  $('stop').disabled = !on;
  $('line').disabled = !on;
  $('export').disabled = on;
  $('import').disabled = on;
}

async function serverFolder(create) {
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle(ROOT, { create });
  return dir.getDirectoryHandle(SERVER, { create });
}

// A pass the relay gave the server earlier (`tunnel.pass`: relay, pass, expiry) that is still
// valid for a while: the server shows it instead of a captcha.
async function hasPass() {
  try {
    const file = await (await serverFolder(true)).getFileHandle('tunnel.pass');
    const [, pass, expires] = (await (await file.getFile()).text()).split('\n');
    return Boolean(pass) && Number(expires) > Date.now() / 1000 + 60;
  } catch {
    return false;
  }
}

// When the relay asks for a captcha before a new tunnel: the check in a window of the relay's
// page (this page is cross-origin isolated and cannot embed it), solved once before the start.
// Returns the solved ticket for the server, '' when none is needed, null when it was not solved.
async function captcha() {
  if (!$('tunnel').checked || (await hasPass())) return '';
  const ticket = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');
  const state = async () => (await fetch(`${CAPTCHA}/captcha/state?t=${ticket}`, { cache: 'no-store' })).json();
  let first;
  try {
    first = await state();
  } catch {
    return ''; // The relay is unreachable: the server reports that itself.
  }
  if (!first.enabled) return '';
  const link = `${first.page}/captcha?t=${ticket}`;
  $('captcha-link').href = link;
  $('captcha').hidden = false;
  window.open(link, '_blank', 'noopener,width=480,height=640');
  try {
    const until = Date.now() + 15 * 60 * 1000;
    while (Date.now() < until) {
      await new Promise((resolve) => setTimeout(resolve, 2000));
      try {
        if ((await state()).solved) return ticket;
      } catch {
        // Try again.
      }
    }
    return null;
  } finally {
    $('captcha').hidden = true;
  }
}

async function start() {
  running(true);
  $('console').textContent = '';
  await serverFolder(true);
  await navigator.storage.persist?.();
  const ticket = await captcha();
  if (ticket === null) {
    print('The check was not completed; press Start to try again.\n');
    running(false);
    return;
  }
  const bytes = new Uint8Array(await (await fetch('soulshale-web.wasm')).arrayBuffer());
  const env = {
    SOULSHALE_DIR: `/${SERVER}`,
    SOULSHALE_LISTEN_FD: '4',
    SOULSHALE_EULA: String($('eula').checked),
    SOULSHALE_TUNNEL__ENABLED: String($('tunnel').checked),
    TMPDIR: '/tmp',
  };
  if (ticket) env.SOULSHALE_TUNNEL_TICKET = ticket;
  try {
    server = await startServer({
      bytes,
      spawn: (kind) => new Worker(new URL(`./${kind}.js`, import.meta.url), { type: 'module' }),
      channel: () => {
        const c = new MessageChannel();
        return [c.port1, c.port2];
      },
      storage: { module: new URL('./storage-opfs.js', import.meta.url).href, root: ROOT },
      env,
      gateway: params.get('gateway') || undefined,
      apiRelay: params.get('api-relay') ?? 'https://tunnel.soulshale.org:25581/fetch?url=',
      onOutput: print,
      onExit: (code, error) => {
        print(`\nThe server ended (exit code ${code})${error ? `: ${error}` : ''}.\n`);
        server = null;
        running(false);
      },
    });
  } catch (error) {
    print(`Cannot start the server: ${error}\n`);
    server = null;
    running(false);
  }
}

async function collect(dir, prefix, out) {
  for await (const [name, handle] of dir.entries()) {
    if (handle.kind === 'directory') await collect(handle, `${prefix}${name}/`, out);
    else out.push([`${prefix}${name}`, new Uint8Array(await (await handle.getFile()).arrayBuffer())]);
  }
  return out;
}

async function exportWorld() {
  // The Vanilla data in `cache/` is downloaded again where the archive is imported.
  const files = (await collect(await serverFolder(true), '', [])).filter(([name]) => !name.startsWith('cache/'));
  const link = document.createElement('a');
  link.href = URL.createObjectURL(zip(files));
  link.download = 'soulshale-server.zip';
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60000);
}

async function importWorld(file) {
  if (!confirm('Replace the server folder in this browser with the archive?')) return;
  const entries = await unzip(await file.arrayBuffer());
  const root = await (await navigator.storage.getDirectory()).getDirectoryHandle(ROOT, { create: true });
  await root.removeEntry(SERVER, { recursive: true }).catch(() => {});
  const base = await root.getDirectoryHandle(SERVER, { create: true });
  for (const [name, data] of entries) {
    const parts = name.split('/').filter((p) => p && p !== '.' && p !== '..');
    const fileName = parts.pop();
    if (!fileName) continue;
    let dir = base;
    for (const part of parts) dir = await dir.getDirectoryHandle(part, { create: true });
    const writable = await (await dir.getFileHandle(fileName, { create: true })).createWritable();
    await writable.write(data);
    await writable.close();
  }
  print(`Imported ${entries.length} files.\n`);
}

const unsupported = problem();
if (unsupported) {
  $('unsupported').textContent = unsupported;
  $('unsupported').hidden = false;
  $('setup').hidden = true;
} else {
  running(false);
  $('eula').addEventListener('change', () => running(server !== null));
  $('start').addEventListener('click', start);
  $('stop').addEventListener('click', () => server && server.stop());
  $('export').addEventListener('click', () => exportWorld().catch((e) => print(`Export failed: ${e}\n`)));
  $('import').addEventListener('change', (event) => {
    const file = event.target.files[0];
    event.target.value = '';
    if (file) importWorld(file).catch((e) => print(`Import failed: ${e}\n`));
  });
  $('command').addEventListener('submit', (event) => {
    event.preventDefault();
    const line = $('line').value.trim();
    if (line && server) {
      print(`> ${line}\n`);
      server.send(line);
    }
    $('line').value = '';
  });
  addEventListener('beforeunload', (event) => {
    if (server) event.preventDefault();
  });
}
