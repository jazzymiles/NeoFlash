const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { resolve } = require('node:path');
const vm = require('node:vm');

test('the actual host keeps scheduling after a startup script failure so Restart can recover', async () => {
  const listeners = new Map(), animation = [], errors = [];
  const elements = new Map();
  let observeResize, appliedWidth;
  function removeListener(key, fn) {
    if (listeners.get(key) === fn) listeners.delete(key);
  }
  const cleanupError = new Error('secondary painter cleanup failure');
  const resizeError = new Error('original resize failure');
  let cleanupFails = true, resizeFails = false, clipClears = 0;
  const paths = require('../path.js');
  const context2d = { setTransform() {}, clearRect() {}, fillRect() {} };
  function element(id) {
    if (!elements.has(id)) elements.set(id, {
      style: {}, dataset: {}, title: '', textContent: '', getContext: () => context2d,
      addEventListener: (name, fn) => listeners.set(`${id}:${name}`, fn),
      removeEventListener: (name, fn) => removeListener(`${id}:${name}`, fn),
      removeAttribute() {}, setAttribute() {},
    });
    return elements.get(id);
  }
  const script = { language: 'java_script', source: 'throw only on the first attempt' };
  let player;
  class Player {
    constructor() { player = this; this.reset(); }
    reset() { this.frame = 0; this.pending = true; this.playing = true; }
    scripts_json() { const pending = this.pending; this.pending = false; return JSON.stringify(pending ? [{ script, target_path: [], event: 'frame' }] : []); }
    lifetime_id() { return 1; }
    is_dispatch_current() { return true; }
    script_overflowed() { return false; }
    child_path() { return 'null'; }
    scene_json() { return '[]'; }
    accessibility_json() { return '[]'; }
    current_frame() { return this.frame; }
    total_frames() { return 120; }
    is_playing() { return this.playing; }
    set_playing(value) { this.playing = value; }
    tick() { this.frame++; }
  }
  const wasm = Object.assign(async () => {}, { WebPlayer: Player });
  const context = vm.createContext({
    console: { error: value => errors.push(value), warn() {}, log() {} },
    document: { getElementById: element, hidden: false, addEventListener() {} },
    atob: value => Buffer.from(value, 'base64').toString('binary'),
    NeoFlashWasm: wasm,
    NeoFlashBundle: { wasm: '', project: { width: 320, height: 200, fps: 60, background: [255, 255, 255, 255] }, warnings: [],
      scripts: [{ ...script, location: 'Startup / frame 1', code: 'if (!globalThis.hasAttempted) { globalThis.hasAttempted = true; throw null; }' }] },
    NeoFlashPaths: { ...paths,
      GradientRenderer: class extends paths.GradientRenderer {
        clear() { super.clear(); if(cleanupFails) { cleanupFails=false; throw cleanupError; } }
      },
      ClipRenderer: class extends paths.ClipRenderer {
        clear() { clipClears++; super.clear(); }
      },
    },
    NeoFlashAccessibility: { SemanticLayer: class { update() { return 0; } } },
    NeoFlashPreview: { Preview: class {
      constructor() { this.view = { scale: 1 }; }
      resize() {
        if (resizeFails) throw resizeError;
        appliedWidth = element('viewport').clientWidth;
      }
    } },
    ResizeObserver: class {
      constructor(callback) { observeResize = callback; }
      observe() {}
      disconnect() { throw new Error('observer disposal failure'); }
    },
    addEventListener(name, fn) { listeners.set(`window:${name}`, fn); },
    removeEventListener(name, fn) { removeListener(`window:${name}`, fn); },
    requestAnimationFrame: callback => animation.push(callback),
  });
  vm.runInContext(fs.readFileSync(resolve(__dirname, '../runtime.js'), 'utf8'), context);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(errors.length, 2);
  assert.equal(errors[0].cause, null);
  assert.equal(errors[1], cleanupError, 'cleanup errors are reported without replacing the primary error');
  assert.equal(clipClears, 1, 'a failed cleanup does not prevent later services from retiring');
  assert.match(element('error').textContent, /Startup \/ frame 1: null/);
  assert.equal(animation.length, 1, 'startup failure must not prevent the animation loop from being installed');
  animation.shift()(0);
  assert.equal(player.frame, 0, 'failed projects do not tick');
  listeners.get('restart:click')();
  assert.equal(element('error').style.display, 'none');
  animation.shift()(100);
  animation.shift()(150);
  assert.equal(player.frame, 1, 'Restart resumes ticking after the original cause is resolved');
  animation.shift()(200);
  assert.ok(context.NeoFlashPlayer.measuredFps > 0, 'the recovered player reports measured FPS');
  context.NeoFlashPlayer.pause();
  assert.equal(context.NeoFlashPlayer.measuredFps, 0, 'Pause clears the stale FPS window');
  context.NeoFlashPlayer.resume();
  assert.equal(context.NeoFlashPlayer.measuredFps, 0, 'Resume starts a fresh FPS window');
  assert.equal(errors.length, 2);
  assert.equal(animation.length, 1, 'recovery does not install a duplicate animation loop');
  const viewport = element('viewport');
  animation.shift()(300);
  const startFrame = player.frame;
  for (let i=1;i<=60;i++) animation.shift()(300 + Math.round(i * 10000 / 60) / 10);
  assert.equal(player.frame - startFrame,60,'rounded 60 Hz callbacks present every frame');
  animation.shift()(1550);
  assert.equal(player.frame - startFrame,61,'a long stall must not hide a burst of timeline ticks');
  animation.shift()(1566.6);
  assert.equal(player.frame - startFrame,62,'the stalled movie has no backlog');
  const animationTick = animation.shift();
  const flushResizeFrame = () => animation.splice(0).forEach(callback => callback());
  viewport.clientWidth = 320;
  observeResize();
  flushResizeFrame();
  assert.equal(appliedWidth, 320, 'ordinary viewport changes apply at the next frame');
  for (const type of ['pointercancel', 'blur', 'pointerup']) {
    const oldWidth = viewport.clientWidth;
    listeners.get('viewport:pointerdown')({ isPrimary: true, button: 0, pointerId: 7 });
    viewport.clientWidth += 40;
    observeResize();
    listeners.get('window:pointerup')({ type: 'pointerup', pointerId: 8 });
    flushResizeFrame();
    assert.equal(appliedWidth, oldWidth, 'a different pointer cannot release the pressed stage');
    const release = type === 'blur' ? { type } : { type, pointerId: 7, target: element('body') };
    listeners.get(`window:${type}`)(release);
    flushResizeFrame();
    assert.equal(appliedWidth, viewport.clientWidth, `${type} releases the pending resize`);
  }
  animation.push(animationTick);
  resizeFails=true;
  assert.doesNotThrow(() => listeners.get('window:resize')());
  assert.equal(errors.at(-1), resizeError, 'browser callbacks use the same original-error boundary');
  assert.match(element('error').textContent, /original resize failure/);
  resizeFails=false;
  listeners.get('restart:click')();
  assert.equal(element('error').style.display, 'none');
  const clearsBeforeDispose=clipClears;
  const staleRestart = listeners.get('restart:click');
  assert.doesNotThrow(() => listeners.get('window:pagehide')({persisted:false}));
  assert.match(errors.at(-1).message, /observer disposal failure/);
  assert.ok(clipClears>clearsBeforeDispose, 'disposal finishes despite an earlier observer failure');
  for (const name of ['viewport:pointerdown', 'window:pointerup', 'window:pointercancel', 'window:blur']) {
    assert.ok(!listeners.has(name), `disposed player detached ${name}`);
  }
  const frame=player.frame;
  animation.shift()(250);
  staleRestart();
  assert.equal(player.frame,frame,'disposed callbacks cannot revive the publication');
});
