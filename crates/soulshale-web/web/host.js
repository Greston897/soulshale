// Starts the server: the shared memory, the kernel worker and one worker per thread of the
// module. Used by the page (`app.js`) and by the tests under Node, which bring their own way to
// start workers.

import { onMessage } from './wasi.js';

// The limits of the memory the module imports (`env.memory`), read from its import section.
export function memoryImport(bytes) {
  let at = 8;
  const leb = () => {
    let result = 0;
    let shift = 0;
    for (;;) {
      const byte = bytes[at++];
      result += (byte & 0x7f) * 2 ** shift;
      if (!(byte & 0x80)) return result;
      shift += 7;
    }
  };
  const name = () => {
    const len = leb();
    const value = new TextDecoder().decode(bytes.subarray(at, at + len));
    at += len;
    return value;
  };
  const limits = () => {
    const flags = bytes[at++];
    const initial = leb();
    const maximum = flags & 1 ? leb() : undefined;
    return { initial, maximum, shared: (flags & 2) !== 0 };
  };
  while (at < bytes.length) {
    const id = bytes[at++];
    const size = leb();
    const end = at + size;
    if (id !== 2) {
      at = end;
      continue;
    }
    for (let count = leb(); count > 0; count--) {
      const module = name();
      const field = name();
      const kind = bytes[at++];
      if (kind === 0) leb();
      else if (kind === 1) {
        at++;
        limits();
      } else if (kind === 2) {
        const memory = limits();
        if (module === 'env' && field === 'memory') return memory;
      } else if (kind === 3) at += 2;
      else if (kind === 4) {
        at++;
        leb();
      }
    }
    break;
  }
  throw new Error('the module imports no memory');
}

// The memory one core's threads may take (their 16 MiB stacks and work) in the shared memory.
const MEMORY_PER_CORE = 128 << 20;

// The cores the server may count on (`SOULSHALE_CORES`; WASI tells it none): the machine's
// (`navigator.hardwareConcurrency`, under Node `os.availableParallelism()`), at most one per
// `MEMORY_PER_CORE` of the memory's `maximum` pages, so the server's worker pools fit in it.
export function hostCores(maximum) {
  const machine = Math.floor(Number(globalThis.navigator?.hardwareConcurrency));
  const cores = Number.isFinite(machine) && machine >= 1 ? machine : 1;
  return Math.max(1, Math.min(cores, Math.floor((maximum * 65536) / MEMORY_PER_CORE)));
}

// Starts the server in `bytes` (the module). `spawn(kind)` starts `kernel.js` or `thread.js`
// as a worker, `channel()` makes a pair of message ports. `args` follow the program name
// (`['settings', 'get']` runs the settings mode instead of the server). Calls
// `onOutput(text, stream)` with the console output, `onEvent(object)` with each status event
// (`{event: 'ready'}`, …, see `src/events.rs`) and `onExit(code, error)` once when it ended.
export async function startServer({ bytes, spawn, channel, storage, env, args = [], gateway, apiRelay, onOutput, onEvent = () => {}, onExit }) {
  // Threads std starts without a size (`thread::scope`) get 1 MiB on WASI, and WebAssembly has
  // no guard page below a stack: an overflow silently overwrites the heap. They get the size
  // of the server's own threads (`soulshale_platform::thread::STACK`).
  const module = await WebAssembly.compile(bytes);
  const limits = memoryImport(bytes);
  const maximum = limits.maximum ?? 16384;
  const memory = new WebAssembly.Memory({ initial: limits.initial, maximum, shared: true });
  env = { RUST_MIN_STACK: String(16 << 20), SOULSHALE_CORES: String(hostCores(maximum)), ...env };
  const ids = new SharedArrayBuffer(4);
  const workers = new Set();
  let ended = false;

  const kernel = spawn('kernel');
  workers.add(kernel);
  await new Promise((ready, failed) => {
    onMessage(kernel, (message) => {
      if (message.ready) ready();
      else if (message.out !== undefined) onOutput(message.out, message.stream);
      else if (message.event !== undefined) onEvent(JSON.parse(message.event));
    });
    if (kernel.addEventListener) kernel.addEventListener('error', failed);
    else if (kernel.on) kernel.on('error', failed);
    kernel.postMessage({ init: { memory, storage, gateway, apiRelay } });
  });

  function end(code, error) {
    if (ended) return;
    ended = true;
    for (const worker of workers) worker.terminate();
    workers.clear();
    onExit(code, error);
  }

  function startThread(tid, arg) {
    const [kernelSide, threadSide] = channel();
    kernel.postMessage({ thread: kernelSide }, [kernelSide]);
    const worker = spawn('thread');
    workers.add(worker);
    onMessage(worker, (message) => {
      if (message.spawn) startThread(message.spawn.tid, message.spawn.arg);
      else if (message.exit !== undefined) end(message.exit, message.error);
      else if (message.done !== undefined) {
        workers.delete(worker);
        worker.terminate();
      }
    });
    const failed = (error) => end(134, String(error && (error.stack || error.message) ? error.stack || error.message : error));
    if (worker.addEventListener) worker.addEventListener('error', failed);
    else if (worker.on) worker.on('error', failed);
    worker.postMessage(
      { module, memory, kernel: threadSide, tid, arg, argv: ['soulshale-web', ...args], env, ids },
      [threadSide],
    );
  }

  startThread(0, 0);
  return {
    // Sends a console line.
    send: (line) => kernel.postMessage({ stdin: `${line}\n` }),
    // Stops the server like `/stop`.
    stop: () => kernel.postMessage({ stdin: 'stop\n' }),
    // Ends every worker at once (the world is not saved).
    kill: () => end(137, 'killed'),
  };
}
