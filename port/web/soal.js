// The web host of the PC port: it runs the game module the macOS build links (guest.wasm, wasm32-wasip1) in a
// browser. It gives the module what port/macos/main.c gives it natively: the WASI calls it uses, answered
// from the export's manifest and files fetched on demand; and the twelve functions of the "soal" module
// (window, frame, sound, controller, and the GL commands, which gl.js draws with WebGL2).
//
// The game's main loop never returns, and a browser shows a canvas only when the script yields. The module
// is therefore started with JavaScript Promise Integration (WebAssembly.promising / Suspending): the frame
// call waits for the next retrace, and opening a file waits for its fetch.

const ERRNO = { OK: 0, BADF: 8, EXIST: 20, NOENT: 44 };
const FILETYPE = { CHARACTER: 2, DIRECTORY: 3, REGULAR: 4 };
const FRAME_MS = 1001 / 60;
const WIDTH = 640, HEIGHT = 480;

/// `a/b/../c` and `./a` as plain relative paths; the root is ''.
function join(base, path) {
  const out = base ? base.split('/') : [];
  for (const part of path.split('/')) {
    if (part === '' || part === '.') continue;
    if (part === '..') out.pop();
    else out.push(part);
  }
  return out.join('/');
}

/// The files of the export: those the manifest lists (fetched when first opened) and those the game writes
/// (the memory card), kept in memory.
class Files {
  constructor(manifest, base) {
    this.base = base;
    this.files = new Map(); // path -> { size, data }
    this.dirs = new Map([['', new Map()]]); // path -> name -> 'dir' | 'file'
    for (const [path, size] of Object.entries(manifest.files)) this.add(path, { size, data: null });
  }

  add(path, file) {
    this.files.set(path, file);
    const parts = path.split('/');
    for (let k = 0; k < parts.length; k++) {
      const dir = parts.slice(0, k).join('/');
      if (!this.dirs.has(dir)) this.dirs.set(dir, new Map());
      this.dirs.get(dir).set(parts[k], k === parts.length - 1 ? 'file' : 'dir');
      if (k < parts.length - 1 && !this.dirs.has(parts.slice(0, k + 1).join('/'))) this.dirs.set(parts.slice(0, k + 1).join('/'), new Map());
    }
  }

  async load(path) {
    const file = this.files.get(path);
    if (!file.data) {
      const response = await fetch(this.base + path.split('/').map(encodeURIComponent).join('/'));
      if (!response.ok) throw new Error(`${path}: HTTP ${response.status}`);
      file.data = new Uint8Array(await response.arrayBuffer());
      file.size = file.data.length;
    }
    return file;
  }
}

/// The WASI preview 1 calls the module imports (see its import section: sixteen of them).
function wasi(files, env, state) {
  const fds = [{ type: 'stdio' }, { type: 'stdio' }, { type: 'stdio' }, { type: 'dir', path: '' }];
  const view = () => new DataView(state.memory.buffer);
  const bytes = () => new Uint8Array(state.memory.buffer);
  const text = (ptr, length) => new TextDecoder().decode(bytes().subarray(ptr, ptr + length));
  const lines = ['', '', ''];
  const print = (fd, chunk) => {
    lines[fd] += new TextDecoder().decode(chunk);
    let at;
    while ((at = lines[fd].indexOf('\n')) >= 0) {
      state.log(lines[fd].slice(0, at));
      lines[fd] = lines[fd].slice(at + 1);
    }
  };
  const alloc = (entry) => {
    let fd = fds.findIndex((f, k) => k > 3 && f === null);
    if (fd < 0) fd = fds.push(null) - 1;
    fds[fd] = entry;
    return fd;
  };
  const environment = Object.entries(env).map(([k, v]) => new TextEncoder().encode(`${k}=${v}\0`));
  const stat = (buffer, type, size) => {
    const v = view();
    for (let k = 0; k < 64; k += 4) v.setUint32(buffer + k, 0, true);
    v.setUint8(buffer + 16, type);
    v.setBigUint64(buffer + 24, 1n, true);
    v.setBigUint64(buffer + 32, BigInt(size), true);
  };
  return {
    environ_sizes_get(count, size) {
      view().setUint32(count, environment.length, true);
      view().setUint32(size, environment.reduce((n, e) => n + e.length, 0), true);
      return ERRNO.OK;
    },
    environ_get(table, buffer) {
      for (const entry of environment) {
        view().setUint32(table, buffer, true);
        bytes().set(entry, buffer);
        table += 4;
        buffer += entry.length;
      }
      return ERRNO.OK;
    },
    clock_time_get(id, precision, time) {
      view().setBigUint64(time, BigInt(Math.round((id === 0 ? Date.now() : performance.now()) * 1e6)), true);
      return ERRNO.OK;
    },
    fd_prestat_get(fd, buffer) {
      if (fd !== 3) return ERRNO.BADF;
      view().setUint32(buffer, 0, true);
      view().setUint32(buffer + 4, 1, true);
      return ERRNO.OK;
    },
    fd_prestat_dir_name(fd, path, length) {
      if (fd !== 3) return ERRNO.BADF;
      bytes().set(new TextEncoder().encode('.').subarray(0, length), path);
      return ERRNO.OK;
    },
    fd_fdstat_get(fd, buffer) {
      const entry = fds[fd];
      if (!entry) return ERRNO.BADF;
      const v = view();
      v.setUint8(buffer, entry.type === 'dir' ? FILETYPE.DIRECTORY : entry.type === 'file' ? FILETYPE.REGULAR : FILETYPE.CHARACTER);
      v.setUint16(buffer + 2, 0, true);
      v.setBigUint64(buffer + 8, 0xFFFFFFFFn, true);
      v.setBigUint64(buffer + 16, 0xFFFFFFFFn, true);
      return ERRNO.OK;
    },
    fd_fdstat_set_flags() {
      return ERRNO.OK;
    },
    // The one call that waits: a file of the manifest is fetched when it is first opened.
    path_open: new WebAssembly.Suspending(async (dirfd, dirflags, pathPtr, pathLength, oflags, rights, inheriting, fdflags, result) => {
      const dir = fds[dirfd];
      if (!dir || dir.type !== 'dir') return ERRNO.BADF;
      const path = join(dir.path, text(pathPtr, pathLength));
      const [create, directory, exclusive, truncate] = [1, 2, 4, 8].map((bit) => (oflags & bit) !== 0);
      if (directory || (files.dirs.has(path) && !files.files.has(path))) {
        if (!files.dirs.has(path)) return ERRNO.NOENT;
        view().setUint32(result, alloc({ type: 'dir', path }), true);
        return ERRNO.OK;
      }
      let file = files.files.get(path);
      if (file && create && exclusive) return ERRNO.EXIST;
      if (!file) {
        if (!create) return ERRNO.NOENT;
        file = { size: 0, data: new Uint8Array(0) };
        files.add(path, file);
      } else {
        try {
          await files.load(path);
        } catch (e) {
          state.log(`[web] ${e.message}`);
          return ERRNO.NOENT;
        }
      }
      if (truncate) {
        file.size = 0;
      }
      view().setUint32(result, alloc({ type: 'file', path, file, at: 0, append: (fdflags & 1) !== 0 }), true);
      return ERRNO.OK;
    }),
    fd_close(fd) {
      if (fd > 3 && fds[fd]) fds[fd] = null;
      return ERRNO.OK;
    },
    fd_read(fd, iovs, count, result) {
      const entry = fds[fd];
      if (!entry || entry.type !== 'file') return ERRNO.BADF;
      let total = 0;
      for (let k = 0; k < count; k++) {
        const target = view().getUint32(iovs + 8 * k, true);
        const length = Math.min(view().getUint32(iovs + 8 * k + 4, true), entry.file.size - entry.at);
        if (length <= 0) break;
        bytes().set(entry.file.data.subarray(entry.at, entry.at + length), target);
        entry.at += length;
        total += length;
      }
      view().setUint32(result, total, true);
      return ERRNO.OK;
    },
    fd_write(fd, iovs, count, result) {
      const entry = fds[fd];
      if (!entry) return ERRNO.BADF;
      let total = 0;
      for (let k = 0; k < count; k++) {
        const source = view().getUint32(iovs + 8 * k, true);
        const length = view().getUint32(iovs + 8 * k + 4, true);
        const chunk = bytes().subarray(source, source + length);
        if (entry.type === 'stdio') {
          print(fd, chunk);
        } else if (entry.type === 'file') {
          const file = entry.file;
          if (entry.append) entry.at = file.size;
          if (entry.at + length > file.data.length) {
            const grown = new Uint8Array(Math.max(entry.at + length, file.data.length * 2));
            grown.set(file.data.subarray(0, file.size));
            file.data = grown;
          }
          file.data.set(chunk, entry.at);
          entry.at += length;
          file.size = Math.max(file.size, entry.at);
        }
        total += length;
      }
      view().setUint32(result, total, true);
      return ERRNO.OK;
    },
    fd_seek(fd, offset, whence, result) {
      const entry = fds[fd];
      if (!entry || entry.type !== 'file') return ERRNO.BADF;
      const from = whence === 0 ? 0 : whence === 1 ? entry.at : entry.file.size;
      entry.at = Math.max(0, from + Number(offset));
      view().setBigUint64(result, BigInt(entry.at), true);
      return ERRNO.OK;
    },
    // Directory entries: next cookie, inode, name length, type, then the name; the last one may be cut by
    // the end of the buffer, and the module asks again from its cookie.
    fd_readdir(fd, buffer, length, cookie, used) {
      const entry = fds[fd];
      if (!entry || entry.type !== 'dir') return ERRNO.BADF;
      const names = [...files.dirs.get(entry.path)];
      let at = 0;
      for (let k = Number(cookie); k < names.length && at < length; k++) {
        const name = new TextEncoder().encode(names[k][0]);
        const record = new Uint8Array(24 + name.length);
        const v = new DataView(record.buffer);
        v.setBigUint64(0, BigInt(k + 1), true);
        v.setBigUint64(8, BigInt(k + 1), true);
        v.setUint32(16, name.length, true);
        v.setUint8(20, names[k][1] === 'dir' ? FILETYPE.DIRECTORY : FILETYPE.REGULAR);
        record.set(name, 24);
        const part = record.subarray(0, Math.min(record.length, length - at));
        bytes().set(part, buffer + at);
        at += part.length;
      }
      view().setUint32(used, at, true);
      return ERRNO.OK;
    },
    path_filestat_get(dirfd, flags, pathPtr, pathLength, buffer) {
      const dir = fds[dirfd];
      if (!dir || dir.type !== 'dir') return ERRNO.BADF;
      const path = join(dir.path, text(pathPtr, pathLength));
      const file = files.files.get(path);
      if (file) stat(buffer, FILETYPE.REGULAR, file.size);
      else if (files.dirs.has(path)) stat(buffer, FILETYPE.DIRECTORY, 0);
      else return ERRNO.NOENT;
      return ERRNO.OK;
    },
    path_create_directory() {
      return ERRNO.OK;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
  };
}

class Exit extends Error {
  constructor(code) {
    super(`exit ${code}`);
    this.code = code;
  }
}

/// The keyboard as the controller, as the port's README has it: Enter START; Z X A S are A B X Y; C is Z;
/// Q and W are L and R; the arrows the control pad; T F G H the main stick; I J K L the C stick. For someone
/// who only reads a scene, Space, Enter and a click or a touch on the picture are A as well, which goes on
/// to the next line of a dialogue (Enter is then START and A at once: the title wants the first, a
/// dialogue the second).
function keyboard(target, picture) {
  const held = new Set();
  target.addEventListener('keydown', (e) => {
    held.add(e.code);
    if (e.code.startsWith('Arrow') || e.code === 'Space') e.preventDefault();
  });
  target.addEventListener('keyup', (e) => held.delete(e.code));
  target.addEventListener('blur', () => held.clear());
  picture.addEventListener('pointerdown', (e) => {
    if (e.button === 0) held.add('Pointer');
  });
  for (const end of ['pointerup', 'pointercancel', 'pointerleave']) picture.addEventListener(end, () => held.delete('Pointer'));
  const buttons = [
    ['KeyZ', 0x0100], ['KeyX', 0x0200], ['KeyA', 0x0400], ['KeyS', 0x0800], ['Enter', 0x1100], ['NumpadEnter', 0x1100], ['KeyC', 0x0010],
    ['KeyW', 0x0020], ['KeyQ', 0x0040], ['ArrowLeft', 0x0001], ['ArrowRight', 0x0002], ['ArrowDown', 0x0004], ['ArrowUp', 0x0008],
    ['Space', 0x0100], ['Pointer', 0x0100],
  ];
  const axis = (minus, plus) => (held.has(plus) ? 100 : 0) - (held.has(minus) ? 100 : 0);
  return (view, pad) => {
    let bits = 0;
    for (const [code, bit] of buttons) if (held.has(code)) bits |= bit;
    view.setUint16(pad, bits, true);
    view.setInt8(pad + 2, axis('KeyF', 'KeyH'));
    view.setInt8(pad + 3, axis('KeyG', 'KeyT'));
    view.setInt8(pad + 4, axis('KeyJ', 'KeyL'));
    view.setInt8(pad + 5, axis('KeyK', 'KeyI'));
    view.setUint8(pad + 6, held.has('KeyQ') ? 255 : 0);
    view.setUint8(pad + 7, held.has('KeyW') ? 255 : 0);
  };
}

/// 32 kHz stereo frames from the game, queued one after another on the page's audio clock. `count` keeps
/// what a test reads: the blocks played, the ones dropped, and each time the queue ran dry (the frame it
/// happened at, and the silence in milliseconds). Without a running audio context the page's clock stands
/// in for the audio clock, so the count is the same with the sound off.
function speaker(state) {
  let context = null, next = 0, clock = false;
  const count = (state.sound = { blocks: 0, dropped: 0, gaps: [] });
  return {
    start() {
      context = new AudioContext({ sampleRate: 32000 });
    },
    play(samples, frames) {
      if (frames === 0) return;
      const running = context && context.state === 'running';
      const now = running ? context.currentTime : performance.now() / 1000;
      // the two clocks do not count from the same moment: when the context starts or is suspended (a page
      // in the background), the queue starts over on the other one
      if (running !== clock) {
        clock = running;
        next = 0;
      }
      // behind the clock (a pause, a slow frame): start again a little ahead of it
      if (next < now + 0.02) {
        if (count.blocks && count.gaps.length < 2000) count.gaps.push([state.shown, Math.round((now + 0.06 - next) * 1000)]);
        next = now + 0.06;
      }
      // too far ahead: the game runs faster than real time, drop what would only add delay
      if (next > now + 0.3) {
        count.dropped++;
        return;
      }
      count.blocks++;
      if (state.heard) state.heard.push(samples.slice(0, 2 * frames)); // options.record: what was played, for a test
      if (running) {
        const buffer = context.createBuffer(2, frames, 32000);
        const left = buffer.getChannelData(0), right = buffer.getChannelData(1);
        for (let k = 0; k < frames; k++) {
          left[k] = samples[2 * k] / 32768;
          right[k] = samples[2 * k + 1] / 32768;
        }
        const source = context.createBufferSource();
        source.buffer = buffer;
        source.connect(context.destination);
        source.start(next);
      }
      next += frames / 32000;
    },
  };
}

/// The software rasterizer's picture (640x480 R G B bytes) on a 2D canvas.
function softwareScreen(canvas) {
  canvas.width = WIDTH;
  canvas.height = HEIGHT;
  const context = canvas.getContext('2d');
  const image = context.createImageData(WIDTH, HEIGHT);
  image.data.fill(255);
  return (rgb) => {
    const out = image.data;
    for (let from = 0, to = 0; from < rgb.length; from += 3, to += 4) {
      out[to] = rgb[from];
      out[to + 1] = rgb[from + 1];
      out[to + 2] = rgb[from + 2];
    }
    context.putImageData(image, 0, 0);
  };
}

/// Run the export at `base` (the folder of manifest.json) on `canvas`. `options`: `renderer` ('webgl2', or
/// 'software' for the port's own rasterizer, which is exact and slow), `mute`, `frames` (stop after that
/// many shown frames), `env` (more settings for the port), `log` (a line the port printed). Resolves with a
/// handle: `state` (`shown` frames, `work` milliseconds the game took for them), `stop()`, and `done`, the
/// exit code when the game ends.
export async function run(canvas, options = {}) {
  if (!WebAssembly.Suspending) {
    throw new Error('this browser lacks JavaScript Promise Integration for WebAssembly (WebAssembly.Suspending), which the web port needs');
  }
  const base = new URL(options.base ?? './', location.href).href;
  const manifest = await (await fetch(base + 'manifest.json')).json();
  const state = { memory: null, shown: 0, fast: 0, work: 0, log: options.log ?? console.log, stop: false, heard: options.record ? [] : null };
  const files = new Files(manifest, base);
  const env = { ...manifest.env, ...(options.env ?? {}) };
  const renderer = options.renderer ?? 'webgl2';
  if (renderer === 'software') env.SOAL_GFX = 'soft';
  if (options.mute) env.SOAL_MUTE = '1';
  const pad = keyboard(window, canvas);
  const sound = speaker(state);
  if (!options.mute) sound.start();
  let gl = null;
  if (renderer === 'webgl2') {
    const { start } = await import('./gl.js');
    gl = start(canvas, state);
  }
  const show = gl ? null : softwareScreen(canvas);
  let nextFrame = performance.now(), resumed = 0;
  const retrace = () => new Promise((resolve) => requestAnimationFrame(resolve));

  const soal = {
    open: () => 1,
    frame: new WebAssembly.Suspending(async (rgb, fast) => {
      if (fast) {
        // the boot before the scene: no picture, no waiting; let the page breathe now and then
        if (++state.fast % 240 === 0) await new Promise((resolve) => setTimeout(resolve));
        nextFrame = performance.now();
        return 0;
      }
      if (show) show(new Uint8Array(state.memory.buffer, rgb, WIDTH * HEIGHT * 3));
      const now = performance.now();
      if (resumed) state.work += now - resumed; // what the game took for this frame, the wait apart
      state.shown++;
      if (state.stop || (options.frames && state.shown >= options.frames)) return 1;
      nextFrame += FRAME_MS;
      if (now - nextFrame > 250) nextFrame = now;
      do await retrace(); while (performance.now() < nextFrame - 1);
      resumed = performance.now();
      return 0;
    }),
    sound: (samples, count) => sound.play(new Int16Array(state.memory.buffer, samples, count * 2), count),
    pad: (address) => pad(new DataView(state.memory.buffer), address),
    rumble: () => {},
    title: () => {},
    gl_start: () => (gl ? 1 : 0),
    gl_state: (address) => gl.state(address),
    gl_draw: (vertices, count) => gl.draw(vertices, count),
    gl_clear: (rect, registers) => gl.clear(rect, registers),
    gl_read: (rect, color, depth) => gl.read(rect, color, depth),
    gl_present: (rect) => gl.present(rect),
  };
  const module = await WebAssembly.compileStreaming(fetch(base + 'guest.wasm'));
  const instance = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: wasi(files, env, state), soal });
  state.memory = instance.exports.memory;
  const handle = { state, stop: () => (state.stop = true) };
  handle.done = WebAssembly.promising(instance.exports._start)().then(
    () => 0,
    (error) => {
      if (error instanceof Exit) return error.code;
      throw error;
    },
  );
  return handle;
}
