const assert = require('node:assert/strict');
const test = require('node:test');
const fs = require('node:fs');
const { resolve } = require('node:path');
const { homedir } = require('node:os');
const { runCargo } = require('../../scripts/test-cargo.cjs');
const { as2Frame, createAs2Methods } = require('../runtime.js');
const root = resolve(__dirname, '../..');

const scripts = [
  { language: 'action_script2', source: 'gotoAndStop("missing"); trace(_currentframe);' },
  { language: 'action_script2', source: 'stop(); gotoAndPlay("missing"); trace(_currentframe);' },
  { language: 'action_script2', source: 'gotoAndStop("END"); gotoAndPlay("BADÀ"); trace(_currentframe);' },
  { language: 'action_script2', source: 'clip.run = function() { gotoAndStop("END"); trace(_currentframe); };' },
  { language: 'action_script2', source: 'run();' },
  { language: 'java_script', source: 'this.run();' },
  { language: 'action_script3', source: 'var callback:Function = run; callback();' },
  { language: 'action_script2', source: 'missing();' },
  { language: 'java_script', source: 'this.gotoAndStop("END");' },
  { language: 'action_script3', source: 'gotoAndStop("END");' },
  { language: 'action_script2', source: 'child.gotoAndStop("END");' },
  { language: 'action_script2', source: 'function call(gotoAndStop) { var jump = gotoAndStop; jump("END"); } call(function(value) { trace(value); });' },
  { language: 'action_script2', source: 'var jump = clip["gotoAndStop"]; jump("END");' },
  { language: 'action_script2', source: 'function call() { var jump = clip["gotoAndStop"]; jump("END"); } call();' },
  { language: 'action_script2', source: 'run = clip["gotoAndStop"]; run("END");' },
  { language: 'action_script2', source: 'var tools = {jump:function() {}}; tools.jump = clip["gotoAndStop"]; tools.jump("END");' },
];
let compiled;
function compileBatch(list, prefix) {
  const localCargo = resolve(homedir(), '.cargo/bin/cargo');
  const result = runCargo(process.env.CARGO || (fs.existsSync(localCargo) ? localCargo : 'cargo'),
    ['run', '--quiet', '--locked', '-p', 'neoflash-script', '--example', 'compile_batch'],
    { cwd: root, encoding: 'utf8', input: JSON.stringify(list), maxBuffer: 8 * 1024 * 1024 });
  assert.equal(result.status, 0, result.stderr);
  const outputs = JSON.parse(result.stdout);
  return list.map((script, index) => {
    assert.ok(outputs[index].Ok, JSON.stringify(outputs[index]));
    return { script, code: outputs[index].Ok, location: `${prefix} ${index}` };
  });
}
function compiledScripts() {
  return compiled ||= compileBatch(scripts, 'timeline fixture');
}
async function harness() {
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const frames = new Map([['[]', 0], ['["clip"]', 0]]);
  const playing = new Map([['[]', true], ['["clip"]', true]]);
  const controls = [];
  const labels = [[4, 'end'], [5, 'SomeFrame'], [2, 'SomeFrame'], [6, 'BADà']];
  const ascii = text => text.replace(/[A-Z]/g, c => c.toLowerCase());
  let queue = [];
  const player = {
    lifetime_id: key => frames.has(key) ? (key === '[]' ? 1 : 2) : 0,
    child_path: (key, name) => JSON.stringify(key === '[]' && name === 'clip' ? ['clip'] : null),
    clip_frame: key => frames.get(key), clip_frame_count: () => 7,
    control(key, command, frame) {
      controls.push([key, command, frame]);
      if (command.startsWith('goto_')) frames.set(key, frame);
      playing.set(key, command === 'play' || command === 'goto_and_play');
      return true;
    },
    resolve_frame: (_key, label) => labels.find(item => item[1] === label)?.[0] ?? -1,
    resolve_frame_as2: (_key, label) => labels.filter(item => ascii(item[1]) === ascii(label)).map(item => item[0]).sort((a, b) => a - b)[0] ?? -1,
    scripts_json() { const result = queue; queue = []; return JSON.stringify(result); },
    is_dispatch_current: () => true, script_overflowed: () => false,
  };
  const result = createRuntimeHost(root, player, compiledScripts());
  function dispatch(index, path = []) {
    queue.push({ target_path: path, target_lifetime: path.length ? 2 : 1, event: { frame: frames.get(JSON.stringify(path)) }, script: scripts[index] });
    result.host.dispatchScripts();
  }
  return { ...result, dispatch, frames, playing, controls };
}

test('AS2 missing labels preserve playing and stopped timelines', async () => {
  const h = await harness();
  h.dispatch(0);
  assert.equal(h.frames.get('[]'), 0); assert.equal(h.playing.get('[]'), true);
  assert.deepEqual(h.controls, []);
  h.dispatch(1);
  assert.equal(h.frames.get('[]'), 0); assert.equal(h.playing.get('[]'), false);
  assert.deepEqual(h.controls, [['[]', 'stop', 0]]);
  h.dispatch(2);
  assert.equal(h.frames.get('[]'), 4); assert.equal(h.playing.get('[]'), false);
  assert.deepEqual(h.traceCalls, [[1], [1], [5]]);
});

test('AS2 closure keeps its root timeline and language across AS2, JS and AS3 callers', async () => {
  for (const caller of [4, 5, 6]) {
    const h = await harness();
    h.dispatch(3);
    h.dispatch(caller, ['clip']);
    assert.equal(h.frames.get('[]'), 4);
    assert.equal(h.frames.get('["clip"]'), 0);
    assert.deepEqual(h.traceCalls, [[5]]);
  }
});

test('unknown dynamic AS2 calls fail with their source location, while JS/AS3 labels remain strict', async () => {
  const h = await harness();
  assert.throws(() => h.dispatch(7), /timeline fixture 7: AS2 timeline function 'missing'.*Define it/);
  for (const caller of [8, 9]) assert.throws(() => h.dispatch(caller), /Frame label 'END' does not exist/);
  h.host.proxyFor([]).missing = 12;
  assert.throws(() => h.dispatch(7), /is missing or is not callable/);
});

test('computed and renamed AS2 goto aliases fail explicitly without changing the target', async () => {
  for (const caller of [12, 13, 14, 15]) {
    const h = await harness();
    assert.throws(() => h.dispatch(caller), /goto method aliases need receiver semantics/);
    assert.deepEqual(h.controls, []);
  }
});

test('AS2 call bridge preserves user methods and getter/argument evaluation order', async () => {
  const h = await harness();
  const calls = [];
  const target = { gotoAndStop(label) { calls.push([this, label]); } };
  h.host.proxyFor([]).child = target;
  h.dispatch(10);
  assert.deepEqual(calls, [[target, 'END']]);
  const bridge = createAs2Methods();
  const order = [];
  const receiver = { get run() { order.push('get'); return function(value) { order.push('call'); assert.equal(this, receiver); return value; }; } };
  assert.equal(bridge.method(receiver, 'run')((order.push('argument'), 17)), 17);
  assert.deepEqual(order, ['get', 'argument', 'call']);
  let evaluated = false;
  assert.throws(() => bridge.method({}, 'missing')((evaluated = true)), /missing/);
  assert.equal(evaluated, true);
  assert.equal(as2Frame('missing', 7, () => -1), null);
  assert.equal(as2Frame('SomeFrame', 7, () => 2), 2);
  assert.equal(as2Frame('3', 7, () => 5), 2, 'numeric strings take precedence over labels');
  assert.equal(as2Frame('3.0', 7, () => 5), 2);
  assert.equal(as2Frame(1.5, 7, () => 5), 0, 'AVM1 truncates fractional frame numbers');
  assert.equal(as2Frame('1.5', 7, () => 5), 0);
  assert.equal(as2Frame(8, 7, () => 5), 6, 'AVM1 clamps frame numbers above totalFrames');
  assert.equal(as2Frame('8', 7, () => 5), 6);
  assert.equal(as2Frame('4294967299', 7, () => 5), 6);
  for (const value of [0, -1, Infinity, NaN, '0', '-1', 'Infinity', 'NaN', null, undefined, false, '']) {
    assert.equal(as2Frame(value, 7, () => 5), null, `AVM1 invalid/non-positive goto (${String(value)}) is a no-op`);
  }
  h.dispatch(11);
  assert.deepEqual(h.traceCalls, [['END']], 'a local parameter shadows the built-in without acquiring timeline behavior');
});

// Two authored scenes run through the real WASM WebPlayer, which flattens them
// into one main timeline; the browser adapter only forwards goto arguments.
test('scenes play as one main timeline with scene-aware goto in AS3 and AS2', async () => {
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const as3 = source => ({ language: 'action_script3', source });
  const as2 = source => ({ language: 'action_script2', source });
  const sceneScripts = [
    as3('trace(currentScene.name, currentFrame, scenes.length, currentScene.numFrames); gotoAndPlay("middle", "Scene 2");'),
    as3('trace(currentScene.name, currentFrame, currentLabel, totalFrames, currentLabels.length); stop();'),
    as2('var nested:MovieClip = createEmptyMovieClip("nested", 10); tellTarget(nested) { gotoAndStop("Scene 1", 3); } trace(_currentframe);'),
    as2('var nested2:MovieClip = createEmptyMovieClip("nested2", 11); tellTarget(nested2) { prevScene(); } trace(_currentframe);'),
  ];
  const key = (frame, label = '') => ({ frame, elements: [], label, tween: null });
  const layer = (id, keys) => ({ id, name: id, visible: true, locked: false, keyframes: keys });
  const scene = (id, name, layers, scripts, frame_count = 3) => ({ id, name, kind: 'movie_clip', timeline: { frame_count, layers, scripts } });
  const project = { format_version: 6, name: 'Scenes', width: 100, height: 100, fps: 24, background: [255, 255, 255, 255], root: 'scene-1', scenes: ['scene-1', 'scene-2'], symbols: [
    scene('scene-1', 'Scene 1', [layer('intro', [key(0, 'begin')])], [{ frame: 0, script: sceneScripts[0] }], 3),
    scene('scene-2', 'Scene 2', [layer('main', [key(0), key(1, 'middle')])], [{ frame: 0, script: sceneScripts[3] }, { frame: 1, script: sceneScripts[1] }, { frame: 2, script: sceneScripts[2] }], 4),
  ] };
  const player = new runtimeWasm.WebPlayer(JSON.stringify(project));
  try {
    assert.equal(player.total_frames(), 7, 'the published main timeline concatenates both scenes');
    const { host, traceCalls } = createRuntimeHost(root, player, compileBatch(sceneScripts, 'scene fixture'));
    host.dispatchScripts();
    assert.deepEqual(traceCalls, [['Scene 1', 1, 2, 3], ['Scene 2', 2, 'middle', 7, 1]]);
    assert.equal(player.current_frame(), 4);
    const rootClip = host.proxyFor([]);
    assert.throws(() => rootClip.gotoAndStop(1, 'Missing'), /Scene 'Missing' was not found\. Available scenes: 'Scene 1', 'Scene 2'/);
    assert.throws(() => rootClip.gotoAndStop('begin', 'Scene 2'), /Frame label 'begin' does not exist in scene 'Scene 2'/);
    assert.equal(player.current_frame(), 4, 'a rejected goto never jumps');
    assert.equal(rootClip._currentframe, 5, 'AS2 _currentframe stays absolute');
    rootClip.nextFrame(); host.dispatchScripts();
    assert.deepEqual(traceCalls.at(-1), [3], 'AS2 gotoAndStop(scene, frame) lands in scene 1');
    assert.equal(player.current_frame(), 2);
    rootClip.nextScene(); host.dispatchScripts();
    assert.deepEqual(traceCalls.slice(-3), [[1], ['Scene 1', 1, 2, 3], ['Scene 2', 2, 'middle', 7, 1]], 'AS2 prevScene returns to scene 1 frame 1');
    rootClip.gotoAndStop(4);
    assert.equal(player.current_frame(), 6, 'AS3 numeric frames are relative to the current scene');
    assert.deepEqual([rootClip.currentScene.name, rootClip.currentFrame, rootClip.scenes.map(item => [item.name, item.numFrames, item.labels.map(label => [label.name, label.frame])])],
      ['Scene 2', 4, [['Scene 1', 3, [['begin', 1]]], ['Scene 2', 4, [['middle', 2]]]]]);
  } finally { player.free(); }
});

test('DM-00..DM-04 + DM-08: >1500 frames reset lifecycleStepCount, AS2 BitmapData signed ARGB & lock/unlock, Matrix slots, batched Graphics, and as_prelude hydration', async () => {
  const vm = require('node:vm');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const localCargo = resolve(homedir(), '.cargo/bin/cargo');
  const cargo = process.env.CARGO || (fs.existsSync(localCargo) ? localCargo : 'cargo');
  const tmpDir = fs.mkdtempSync(resolve(root, 'target/doom-rt-reg-'));
  const as2Src = `
    import flash.display.BitmapData;
    import flash.geom.Matrix;
    import flash.geom.Point;
    import flash.geom.Rectangle;
    stop();
    var bmp:BitmapData = new BitmapData(16.9, 16.2, true, (0xFF << 24) | 0x112233);
    bmp.lock();
    bmp.setPixel32(2.7, 3.9, (0xFF << 24) | 0xCC5511);
    bmp["setPixel"](1, 1, 0xABCDEF);
    bmp.fillRect(new Rectangle(4.2, 4.8, 4.6, 4.1), (0xFF << 24) | 0x22AA44);
    bmp.unlock();
    Mouse.unlock();
    var px:Number = bmp.getPixel(2, 3);
    var pxBracket:Number = bmp.getPixel(1, 1);
    var pxRect:Number = bmp.getPixel(5, 5);

    // [AUD-02]: same-frame BitmapData.draw(mc) + duplicateMovieClip() must flush pendingGraphicsOps!
    var srcClip:MovieClip = createEmptyMovieClip("srcClip", 5);
    srcClip.beginFill(0xDD2244, 100);
    srcClip.moveTo(0, 0);
    srcClip.lineTo(8, 0);
    srcClip.lineTo(8, 8);
    srcClip.lineTo(0, 8);
    srcClip.endFill();
    var snapBmp:BitmapData = new BitmapData(8, 8, false, 0x000000);
    snapBmp.draw(srcClip);
    var drawnPx:Number = snapBmp.getPixel(4, 4);
    var dupClip:MovieClip = srcClip.duplicateMovieClip("dupClip", 6);
    var dupSnapBmp:BitmapData = new BitmapData(8, 8, false, 0x000000);
    dupSnapBmp.draw(dupClip);
    var dupPx:Number = dupSnapBmp.getPixel(4, 4);

    // [AUD-07]: Matrix dirty slots sync into WASM rotate() without losing tx
    var syncMat:Matrix = new Matrix();
    syncMat.tx = 42;
    syncMat.rotate(0);

    var view:MovieClip = createEmptyMovieClip("view", 10);
    var mat:Matrix = new Matrix();
    var ticks:Number = 0;
    onEnterFrame = function():Void {
      ticks++;
      mat.a = 1; mat.d = 1; mat.tx = ticks & 7; mat.ty = 0;
      view.clear();
      view.beginBitmapFill(bmp, mat, true, false);
      view.moveTo(0, 0);
      view.lineTo(32, 0);
      view.lineTo(32, 32);
      view.lineTo(0, 32);
      view.endFill();
      view.beginFill((0xFF << 24) | 0x4488CC, 100);
      view.moveTo(0, 0);
      view.lineTo(8, 0);
      view.lineTo(8, 8);
      view.endFill();
    };
    trace("init:" + px.toString(16) + ":" + pxBracket.toString(16) + ":" + pxRect.toString(16) + ":" + drawnPx.toString(16) + ":" + dupPx.toString(16) + ":" + syncMat.tx);
  `;
  const project = {
    format_version: 6,
    name: 'DoomRuntimeRegression',
    width: 64,
    height: 64,
    fps: 30,
    background: [0, 0, 0, 255],
    script_language: 'action_script2',
    root: 'scene-1',
    symbols: [{
      id: 'scene-1',
      name: 'Scene 1',
      kind: 'movie_clip',
      timeline: {
        frame_count: 2,
        layers: [{ id: 'l1', name: 'Layer 1', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
        scripts: [{ frame: 0, script: { language: 'action_script2', source: as2Src } }],
      },
    }],
  };
  let player;
  try {
    const nflashPath = resolve(tmpDir, 'doom-reg.nflash');
    const outDir = resolve(tmpDir, 'html5');
    fs.writeFileSync(nflashPath, JSON.stringify(project));
    const exported = runCargo(
      cargo,
      ['run', '--quiet', '--locked', '-p', 'neoflash-export', '--', nflashPath, '--output', outDir],
      { cwd: root, encoding: 'utf8', maxBuffer: 8 * 1024 * 1024 },
    );
    assert.equal(exported.status, 0, exported.error?.message || exported.stderr);
    const ctx = vm.createContext({});
    vm.runInContext(fs.readFileSync(resolve(outDir, 'bundle.js'), 'utf8'), ctx);
    const bundle = vm.runInContext('globalThis.NeoFlashBundle', ctx);
    assert.equal(bundle.as_prelude, undefined, 'standard HTML5 export externalizes as_prelude out of bundle.js');
    const extIntrinsics = fs.readFileSync(resolve(outDir, 'as-intrinsics.js'), 'utf8');
    assert.ok(extIntrinsics.length > 10000 && extIntrinsics.includes('__neoflashAsIntrinsics'), 'exported package ships shared as-intrinsics.js');
    assert.ok(bundle.scripts[0].code.includes('/*__NF_AS_PRELUDE__*/'), 'script code uses deduplicated prelude marker');

    player = new runtimeWasm.WebPlayer(JSON.stringify(bundle.project));
    const scripts = bundle.scripts.map(item => ({
      script: { language: item.language, source: item.source },
      code: item.code,
      location: item.location,
    }));
    let runtimeHost;
    try {
      const created = createRuntimeHost(root, player, scripts, { bundle });
      runtimeHost = created.host;
      runtimeHost.dispatchScripts();
      assert.deepEqual(created.traceCalls, [['init:cc5511:abcdef:22aa44:dd2244:dd2244:42']]);

      // [AUD-07]: Point.offset overflow must roll back atomically without mutating x!
      const geom = require('../geom.js').create(runtimeWasm);
      const pt = new geom.Point(5, 1e308);
      assert.throws(() => pt.offset(10, 1e308), RangeError);
      assert.equal(pt.x, 5, 'Point.offset atomic rollback keeps x unchanged on y overflow');

      // [AUD-03]: LegacyInput hasKeyListeners stays false until Key is actually used, and Mouse.onMouseMove is 0-arg
      const events = require('../events.js').create({ alive: () => true, parentOf: () => null, localPoint: (_t, x, y) => [x, y], globalPoint: (_t, x, y) => [x, y] });
      const stg = require('../stage.js').create({ events, width: 100, height: 100, alive: () => true, localPoint: (_t, x, y) => [x, y], parentOf: () => null, resolveInput: t => t, isInputEnabled: () => true });
      const leg = require('../legacy-input.js').create({ stage: stg.stage });
      stg.handleKey('keyDown', { keyCode: 32, charCode: 32 });
      assert.equal(leg.hasKeyListeners(), false, 'scriptless keyDown must not mark hasKeyListeners true');
      assert.equal(leg.Key.isDown(32), true);
      assert.equal(leg.hasKeyListeners(), true, 'polling Key.isDown marks hasKeyListeners true');
      let moveArity = -1;
      leg.Mouse.addListener({ onMouseMove() { moveArity = arguments.length; } });
      stg.requestOptInPointerLock();
      stg.handlePointer('mouseMove', { movementX: 7, movementY: -3 });
      assert.equal(moveArity, 0, 'Flash Player 8 Mouse.onMouseMove receives 0 arguments');
      assert.equal(leg.Mouse.movementX, 7);
      // [T-493]: W3C Pointer Events §10.2 forbids setPointerCapture while Pointer Lock is active (throws InvalidStateError).
      const mockCanvas = {
        setPointerCapture() { const err = new Error("Failed to execute 'setPointerCapture' on 'Element'"); err.name = 'InvalidStateError'; throw err; },
        hasPointerCapture() { return true; },
        releasePointerCapture() { const err = new Error('InvalidStateError'); err.name = 'InvalidStateError'; throw err; },
      };
      const stgLocked = require('../stage.js').create({ events, canvas: mockCanvas, document: { pointerLockElement: mockCanvas }, width: 100, height: 100, alive: () => true, localPoint: (_t, x, y) => [x, y], parentOf: () => null, resolveInput: t => t, isInputEnabled: () => true });
      const legLocked = require('../legacy-input.js').create({ stage: stgLocked.stage });
      let downCount = 0;
      legLocked.Mouse.addListener({ onMouseDown() { downCount++; } });
      stgLocked.handlePointer('pointerdown', { target: mockCanvas, pointerId: 1, button: 0, clientX: 20, clientY: 20 });
      stgLocked.handlePointer('pointerup', { target: mockCanvas, pointerId: 1, button: 0, clientX: 20, clientY: 20 });
      assert.equal(downCount, 1, 'pointerdown while Pointer Lock is active or setPointerCapture throws InvalidStateError must not crash Stage input');
      legLocked.dispose();
      leg.dispose();

      // [T-494]: WebAudio unlockFromUserInput unlocks 'ready' audio on first gesture, ignores non-gestures without throwing, respects mute, and bounds pre-gesture channels
      {
        let gestureActive = false;
        let fakeNow = 0;
        const gains = [];
        const fakeCtx = {
          state: 'suspended',
          sampleRate: 44100,
          currentTime: 0,
          destination: {},
          resume() { this.state = 'running'; return Promise.resolve(); },
          close() { this.state = 'closed'; return Promise.resolve(); },
          decodeAudioData() { return Promise.resolve({ numberOfChannels: 1, sampleRate: 44100, length: 2, duration: 2 / 44100 }); },
          createGain() { const g = { gain: { value: 1 }, connect() {}, disconnect() {} }; gains.push(g); return g; },
          createStereoPanner() { return { pan: { value: 0 }, connect() {}, disconnect() {} }; },
          createBufferSource() { return { buffer: null, loop: false, loopStart: 0, loopEnd: 0, onended: null, connect() {}, disconnect() {}, start() {}, stop() {} }; },
        };
        const minWav = Buffer.alloc(48);
        minWav.write('RIFF', 0); minWav.writeUInt32LE(40, 4); minWav.write('WAVEfmt ', 8); minWav.writeUInt32LE(16, 16);
        minWav.writeUInt16LE(1, 20); minWav.writeUInt16LE(1, 22); minWav.writeUInt32LE(44100, 24); minWav.writeUInt32LE(88200, 28);
        minWav.writeUInt16LE(2, 32); minWav.writeUInt16LE(16, 34); minWav.write('data', 36); minWav.writeUInt32LE(4, 40);
        const evMod = require('../events.js');
        const fakeBinary = {
          ByteArray: class {},
          toBytes(b) { return b instanceof Uint8Array ? b : new Uint8Array(b.bytes || minWav); },
        };
        const fakeNet = {
          URLRequest: Object.assign(function(u) { this.url = u; this.method = 'GET'; this.data = null; }, { __nfIs: () => true }),
          IOErrorEvent: class extends evMod.Event { constructor(t) { super(t); } },
          URLLoader: function() {
            const handlers = {};
            this.dataFormat = 'binary'; this.bytesLoaded = minWav.length; this.bytesTotal = minWav.length;
            this.data = { bytes: minWav, clear() {} };
            this.addEventListener = (n, fn) => { handlers[n] = fn; };
            this.load = () => { handlers.complete?.(); };
            this.close = () => {};
          },
          mediaSource: () => ({ kind: 'bytes', bytes: new Uint8Array(minWav) }),
        };
        let timelineStops = 0;
        const aud = require('../audio.js').create({
          events: require('../events.js'),
          net: fakeNet,
          onStopAll: () => timelineStops++,
          binary: fakeBinary,
          player: { as2_sound_resource: () => JSON.stringify('sfx.mp3') },
          createContext: () => fakeCtx,
          isUserGesture: () => gestureActive,
          now: () => fakeNow,
        });
        const sfx = new aud.LegacySound();
        sfx.attachSound('sfx');
        await new Promise(r => setTimeout(r, 10));
        assert.equal(aud.status().state, 'ready');
        assert.equal(aud.status().unlocked, false);
        assert.equal(await aud.unlockFromUserInput(), false, 'non-gesture event silently returns false without throwing');
        // Fire 40 one-shot sounds before gesture: must evict oldest unstarted instead of throwing RangeError at 32!
        for (let k = 0; k < 40; k++) sfx.start(0, 1);
        fakeNow = 3.0; // Advance > 1.5s so stale pre-gesture one-shots expire instead of blasting all at once
        gestureActive = true;
        assert.equal(await aud.unlockFromUserInput(), true, 'first real gesture unlocks ready/pending audio');
        assert.equal(aud.status().unlocked, true);
        assert.equal(aud.status().active, 0, 'stale pre-gesture one-shot SFX (>1.5s old) were retired cleanly on unlock');
        const music = new aud.LegacySound(undefined);
        const clip = new aud.LegacySound({});
        music.attachSound('music');
        clip.attachSound('local');
        await new Promise(r => setTimeout(r, 10));
        music.start(0,100);
        clip.start(0,4);
        sfx.start();
        assert.equal(aud.status().active,3);
        clip.stop();
        assert.equal(aud.status().active,2,'a clip stop leaves unrelated music playing');
        sfx.stop('sfx');
        assert.equal(aud.status().active,1,'named stop leaves other linkages playing');
        assert.equal(timelineStops,0);
        clip.start();
        sfx.stop();
        assert.equal(aud.status().active,0,'an untargeted attached sound stops all movie channels');
        assert.equal(timelineStops,1);
        music.start();
        const external = new aud.LegacySound();
        external.loadSound('external.mp3');
        await new Promise(r => setTimeout(r, 10));
        external.start();
        external.stop();
        assert.equal(aud.status().active,1,'an external sound only stops its own transport');
        new aud.LegacySound().stop();
        assert.equal(aud.status().active,0,'a global sound also works without an attachment');
        assert.equal(timelineStops,2);
        await aud.setMuted(true);
        assert.equal(aud.status().muted, true);
        assert.equal(await aud.unlockFromUserInput(), false, 'subsequent input respects explicit Mute state');
        aud.dispose();
      }

      // Run 1,500 consecutive frames (> 6,000 lifecycle phases, well past the old 4,096 cap at 34.1s!)
      for (let f = 0; f < 1500; f++) {
        player.tick();
        runtimeHost.dispatchScripts();
        runtimeHost.broadcastFrame();
      }
      const rootClip = runtimeHost.proxyFor([]);
      assert.equal(rootClip.ticks, 1500, 'all 1,500 onEnterFrame ticks executed without Script event limit exceeded');
      const snap = runtimeHost.display().snapshot();
      assert.ok(Array.isArray(snap.draws) && snap.draws.length >= 2, 'batched Graphics commands flushed into rendered scene');
    } finally {
      runtimeHost?.disposeFamily?.();
    }
  } finally {
    if (player) player.free();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
