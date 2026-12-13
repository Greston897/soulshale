// The page: starts and stops the server, shows its console, exports and imports the server
// folder. The server's files are in the origin private file system under `soulshale/`.

import { startServer } from './host.js';
import { unzip, zip } from './zip.js';

const $ = (id) => document.getElementById(id);
const ROOT = 'soulshale';
const SERVER = 'server';
const params = new URLSearchParams(location.search);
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

async function start() {
  running(true);
  $('console').textContent = '';
  await serverFolder(true);
  await navigator.storage.persist?.();
  const bytes = new Uint8Array(await (await fetch('soulshale-web.wasm')).arrayBuffer());
  const env = {
    SOULSHALE_DIR: `/${SERVER}`,
    SOULSHALE_LISTEN_FD: '4',
    SOULSHALE_EULA: String($('eula').checked),
    SOULSHALE_TUNNEL__ENABLED: String($('tunnel').checked),
    TMPDIR: '/tmp',
  };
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
