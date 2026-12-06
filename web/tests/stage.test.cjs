const test = require('node:test');
const assert = require('node:assert/strict');
const Events = require('../events.js');
const { create, computeStageLayout, Stage, StageScaleMode, StageAlign, StageDisplayState, StageQuality,
  Keyboard, KeyLocation, KeyboardType, MouseCursor, MouseCursorData, AccessibilityProperties, collectProjectAccessibilityEntries } = require('../stage.js');

// A real EventTarget drives the adapter's installed native listeners; no direct callback invocation.
class Surface extends EventTarget {
  focus() { this.focusCalls = (this.focusCalls || 0) + 1; }
  send(type, data = {}) {
    const event = new globalThis.Event(type, { cancelable: true });
    for (const [key, value] of Object.entries(data)) Object.defineProperty(event, key, { value });
    this.dispatchEvent(event); return event;
  }
}
function setup(extra = {}) {
  const canvas = new Surface(), keyboard = new Surface(), resizeTarget = new Surface();
  const root = { name: 'root' }, child = { name: 'child', parent: root };
  const live = new Set([root, child]);
  let controller, errors = [], input = [], rate = 24, after = 0;
  const alive = node => node === controller?.stage || live.has(node);
  const hub = Events.create({ parentOf: node => node === root ? controller.stage : node.parent,
    alive, globalPoint: (_target, x, y) => [x + 100, y + 50] });
  Object.assign(root, hub.methods(root)); Object.assign(child, hub.methods(child));
  controller = create({ events: hub, width: 800, height: 600, frameRate: 24, canvas,
    keyboardTarget: keyboard, resizeTarget, alive, hitTest: event => event.hit || child,
    coordinates: event => Number.isFinite(event.clientX) ? [event.clientX / 2, event.clientY / 2] : null,
    localPoint: (_node, x, y) => [x - 100, y - 50],
    getFrameRate: () => rate, setFrameRate: value => { rate = value; },
    onError: error => errors.push(error), onLegacyInput: (...args) => input.push(args),
    afterInput: () => after++, ...extra });
  return { controller, stage: controller.stage, hub, root, child, live, canvas, keyboard, resizeTarget, errors, input, after: () => after };
}

test('Stage singleton exposes logical dimensions, transient frame rate and validated focus', () => {
  const { stage, child, live, canvas } = setup();
  assert.equal(stage instanceof Stage, true);
  assert.equal(Events.EventDispatcher.__nfIs(stage), true);
  assert.equal(Stage.__nfIs(stage), true);
  assert.throws(() => new Stage(), /created by the player/);
  assert.deepEqual([stage.stageWidth, stage.stageHeight], [800, 600]);
  assert.equal(Reflect.set(stage, 'stageWidth', 1), false);
  assert.equal(Reflect.set(stage, 'allowsFullScreen', true), false);
  assert.equal(Reflect.set(stage, 'wmodeGPU', true), false);
  stage.frameRate = 30;
  assert.equal(stage.frameRate, 30);
  assert.throws(() => { stage.frameRate = Infinity; }, /frameRate/);
  assert.equal(stage.frameRate, 30);
  stage.focus = child;
  assert.equal(stage.focus, child); assert.equal(canvas.focusCalls, 1);
  live.delete(child); assert.equal(stage.focus, null);
  assert.throws(() => { stage.focus = child; }, /active display/);
});

test('installed pointer listeners use stage/local coordinates, focus, bubbling, default prevention and legacy bridge once', () => {
  const { controller, stage, root, child, canvas, input } = setup();
  const seen = [];
  stage.addEventListener(Events.MouseEvent.MOUSE_DOWN, event => seen.push(['capture', event.eventPhase]), true);
  child.addEventListener(Events.MouseEvent.MOUSE_DOWN, event => {
    seen.push(['target', event.localX, event.localY, event.stageX, event.stageY, event.buttonDown]); event.preventDefault();
  });
  root.addEventListener(Events.MouseEvent.MOUSE_DOWN, event => seen.push(['bubble', event.target.name]));
  controller.attach(); controller.attach();
  const event = canvas.send('pointerdown', { clientX: 240, clientY: 160, buttons: 1, button: 0 });
  assert.deepEqual(seen, [['capture', 1], ['target', 20, 30, 120, 80, true], ['bubble', 'child']]);
  assert.equal(event.defaultPrevented, true);
  assert.deepEqual([stage.mouseX, stage.mouseY, stage.focus], [120, 80, child]);
  assert.equal(input.length, 1); assert.equal(input[0][0], 'mouseDown');
  canvas.send('click', { clientX: 240, clientY: 160 });
  assert.equal(input.length, 1, 'runtime retains sole ownership of authored Click dispatch');
  const clicks = [];
  child.addEventListener('click', event => clicks.push(event.target));
  controller.handlePointer('click', { isPrimary: false, pointerType: 'mouse', button: 0 }, child);
  assert.deepEqual(clicks, [child], 'click does not inherit the pointer tracking primary-contact filter');
  controller.handlePointer('pointerdown', { isPrimary: false, pointerType: 'touch' }, child);
  assert.equal(input.length, 2, 'secondary pointer tracking remains ignored');
  const native = setup({onFocusChanged:()=>true});native.controller.attach();
  assert.equal(native.canvas.send('pointerdown',{button:0}).defaultPrevented,true,'Canvas focus default must not steal focus from a newly opened native editor');
  assert.equal(native.canvas.focusCalls,undefined);
  const editor = new Surface();editor.addEventListener('pointerdown',event=>native.controller.handlePointer('pointerdown',event,native.child));
  assert.equal(editor.send('pointerdown',{button:0}).defaultPrevented,false,'native editor retains browser caret and selection behavior');
  native.controller.dispose();

});

test('keyboard routes to current focus, bubbles to Stage, preserves modifiers and supports native key-code fallback', () => {
  const { controller, stage, root, child, keyboard } = setup(), seen = [];
  stage.focus = child;
  child.addEventListener('keyDown', event => {
    seen.push([event.target.name, event.charCode, event.keyCode, event.shiftKey, event.commandKey]); event.preventDefault();
  });
  stage.addEventListener('keyDown', event => seen.push(['stage', event.currentTarget === stage]));
  controller.attach();
  assert.equal(keyboard.send('keydown', { key: 'A', code: 'KeyA', shiftKey: true, metaKey: true }).defaultPrevented, true);
  assert.deepEqual(seen, [['child', 65, 65, true, true], ['stage', true]]);
  stage.focus = root;
  keyboard.send('keydown', { key: 'ArrowLeft', code: 'ArrowLeft' });
  assert.deepEqual(seen.at(-1), ['stage', true]);
  const count = seen.length;
  keyboard.send('keydown', { isComposing: true, key: 'x' });
  assert.equal(seen.length, count, 'IME composition is not fabricated as Flash keyboard input');
});

test('logical resize only emits on changes; tick broadcasts without bubbling; reset clears focus and Stage handlers', () => {
  let dimensions = [800, 600];
  const { controller, stage, root, child, resizeTarget } = setup({ getSize: () => dimensions }), seen = [];
  stage.addEventListener('resize', event => seen.push(['resize', event.target.stageWidth, event.target.stageHeight]));
  stage.addEventListener('enterFrame', () => seen.push('stage'));
  root.addEventListener('enterFrame', () => seen.push('root'));
  child.addEventListener('enterFrame', () => seen.push('child'));
  controller.attach();
  resizeTarget.send('resize'); assert.equal(seen.length, 0);
  dimensions = [900, 650]; resizeTarget.send('resize');
  controller.tick([root, child]);
  assert.deepEqual(seen, [['resize', 900, 650], 'stage', 'root', 'child']);
  stage.focus = child; stage.frameRate = 60; controller.reset();
  assert.equal(stage.focus, null); assert.equal(stage.hasEventListener('enterFrame'), false);
  assert.deepEqual([stage.stageWidth, stage.stageHeight, stage.frameRate], [800, 600, 24]);
});

test('input errors preserve thrown value and dispose removes actual installed DOM listeners', () => {
  const { controller, child, canvas, errors, input } = setup();
  const token = {};
  child.addEventListener('mouseUp', () => { throw token; });
  controller.attach(); canvas.send('pointerup', { clientX: 20, clientY: 30 });
  assert.equal(errors[0], token); assert.equal(input.length, 0);
  controller.dispose();
  canvas.send('pointerup'); assert.equal(errors.length, 1);
  controller.attach(); canvas.send('pointerup'); assert.equal(errors.length, 2);
});

test('semantic clicks accept an explicit live target; replacement focus falls back to Stage', () => {
  const { controller, stage, child, root, live } = setup(), seen = [];
  root.addEventListener('click', event => seen.push(event.target));
  controller.handlePointer('click', {}, root);
  assert.deepEqual(seen, [root]);
  stage.focus = child; live.delete(child);
  stage.addEventListener('keyUp', event => seen.push(event.target));
  controller.handleKey('keyup', { key: 'Escape', code: 'Escape' });
  assert.equal(seen.at(-1), stage);
});

test('hover callback removal does not dispatch to a dead lifetime; editor text input is not hijacked', () => {
  const { controller, stage, child, live, input } = setup();
  child.addEventListener('mouseOver', () => live.delete(child));
  assert.equal(controller.handlePointer('pointermove', { clientX: 30, clientY: 40 }), true);
  assert.equal(input.length, 0);
  let keys = 0;
  stage.addEventListener('keyDown', () => keys++);
  controller.handleKey('keydown', { key: 'a', target: { tagName: 'INPUT' } });
  controller.handleKey('keydown', { key: 'a', target: { isContentEditable: true } });
  assert.equal(keys, 0);
});

test('actual runtime proxies share Stage ancestry, event facades, keyboard routing and replacement lifetimes', async () => {
  const { resolve } = require('node:path');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  let childLifetime = '2';
  const nodes = () => [
    { path: [], name: 'Scene', lifetime_id: '1', owner: 'movie_clip', world: [1, 0, 0, 1, 0, 0], class_name: null },
    { path: ['card'], name: 'card', lifetime_id: childLifetime, owner: 'movie_clip', world: [1, 0, 0, 1, 100, 50], class_name: null },
  ];
  const player = {
    lifetime_id: key => key === '[]' ? '1' : childLifetime,
    display_nodes_json: () => JSON.stringify(nodes()),
    child_path: (_key, name) => JSON.stringify(name === 'card' ? ['card'] : null),
    scripts_json: () => '[]', script_overflowed: () => false,
  };
  const { host } = createRuntimeHost(resolve(__dirname, '../..'), player, [], { project: { width: 800, height: 600, fps: 24 } });
  const root = host.proxyFor([]), card = root.card, stage = root.stage, seen = [];
  assert.equal(root.parent, stage); assert.equal(card.stage, stage);
  assert.equal(Events.EventDispatcher.__nfIs(card), true);
  assert.equal(host.program().type('flash.events.Event'), Events.Event);
  stage.addEventListener('click', event => seen.push(['stage', event.eventPhase]), true);
  card.addEventListener('click', event => seen.push(['card', event.currentTarget === card]));
  root.addEventListener('click', event => seen.push(['root', event.target === card]));
  host.stage().handlePointer('click', {}, card);
  assert.deepEqual(seen, [['stage', 1], ['card', true], ['root', true]]);
  stage.focus = card;
  card.addEventListener('keyDown', event => seen.push(['key', event.keyCode]));
  host.stage().handleKey('keydown', { key: 'ArrowRight', code: 'ArrowRight' });
  assert.deepEqual(seen.at(-1), ['key', 39]);
  childLifetime = '3'; host.attachNewInstances();
  assert.equal(stage.focus, null);
  const replacement = root.card;
  assert.notEqual(replacement, card);
  assert.equal(replacement.hasEventListener('click'), false);
  assert.throws(() => card.dispatchEvent(new Events.Event('click')), /removed or replaced/);
});

test('Stage scaleMode, align, quality, displayState, color, metrics, flags and invalidate/render contract', () => {
  let requestedFs = null, exitedFs = 0, invalidatedCount = 0;
  const { controller, stage, root, child, canvas } = setup({
    color: 0x336699,
    screen: { width: 1920, height: 1080 },
    devicePixelRatio: 2,
    numChildren: () => 3,
    allowsFullScreen: false,
    onInvalidate: () => invalidatedCount++,
  });
  assert.equal(stage.scaleMode, StageScaleMode.SHOW_ALL);
  stage.scaleMode = StageScaleMode.NO_SCALE;
  assert.equal(stage.scaleMode, 'noScale');
  assert.throws(() => { stage.scaleMode = 'bogus'; }, err => err.name === 'ArgumentError');

  assert.equal(stage.align, '');
  stage.align = 'lt';
  assert.equal(stage.align, StageAlign.TOP_LEFT);
  stage.align = StageAlign.BOTTOM_RIGHT;
  assert.equal(stage.align, 'BR');
  stage.align = '';
  assert.equal(stage.align, '');
  assert.throws(() => { stage.align = 'CENTER'; }, err => err.name === 'ArgumentError');

  assert.equal(stage.quality, 'HIGH');
  stage.quality = StageQuality.HIGH_8X8_LINEAR;
  assert.equal(stage.quality, '8X8LINEAR');
  stage.quality = StageQuality.LOW;
  assert.equal(stage.quality, 'LOW');
  assert.throws(() => { stage.quality = 'ultra'; }, err => err.name === 'ArgumentError');

  assert.equal(stage.displayState, StageDisplayState.NORMAL);
  assert.equal(stage.allowsFullScreen, false);
  assert.equal(stage.allowsFullScreenInteractive, false);
  assert.throws(() => { stage.displayState = StageDisplayState.FULL_SCREEN; }, err => err.name === 'SecurityError');
  const fsHost = setup({
    allowsFullScreen: true,
    allowsFullScreenInteractive: true,
    requestFullscreen: state => { requestedFs = state; return true; },
    exitFullscreen: () => { exitedFs++; },
  });
  fsHost.stage.displayState = StageDisplayState.FULL_SCREEN_INTERACTIVE;
  assert.equal(requestedFs, 'fullScreenInteractive');
  assert.equal(fsHost.stage.displayState, 'fullScreenInteractive');
  fsHost.stage.displayState = StageDisplayState.NORMAL;
  assert.equal(exitedFs, 1);
  assert.equal(fsHost.stage.displayState, 'normal');

  assert.equal(stage.color, 0x336699);
  stage.color = 0xff112233;
  assert.equal(stage.color, 0x112233);
  assert.equal(stage.fullScreenWidth, 1920);
  assert.equal(stage.fullScreenHeight, 1080);
  assert.equal(stage.contentsScaleFactor, 2);
  assert.equal(stage.numChildren, 3);
  assert.equal(stage.tabChildren, true);
  stage.tabChildren = false;
  assert.equal(stage.tabChildren, false);
  assert.equal(stage.stageFocusRect, true);
  stage.stageFocusRect = false;
  assert.equal(stage.stageFocusRect, false);

  controller.attach();
  assert.equal(canvas.send('contextmenu').defaultPrevented, false);
  stage.showDefaultContextMenu = false;
  assert.equal(canvas.send('contextmenu').defaultPrevented, true);

  const downTargets = [];
  stage.addEventListener(Events.MouseEvent.MOUSE_DOWN, event => downTargets.push(event.target === stage ? 'stage' : event.target.name));
  stage.mouseChildren = false;
  canvas.send('pointerdown', { clientX: 40, clientY: 40, button: 0, buttons: 1 });
  assert.deepEqual(downTargets, ['stage']);

  const renders = [];
  stage.addEventListener(Events.Event.RENDER, () => {
    renders.push('stage');
    if (renders.length === 1) stage.invalidate();
  });
  child.addEventListener(Events.Event.RENDER, () => renders.push('child'));
  stage.invalidate();
  assert.equal(invalidatedCount, 1);
  assert.deepEqual(renders, [], 'Event.RENDER waits for tick/render flush rather than firing synchronously');
  controller.tick([root, child]);
  assert.deepEqual(renders, ['stage', 'child'], 're-invalidating inside RENDER schedules next render without recursion');
  controller.flushRender([root, child]);
  assert.deepEqual(renders, ['stage', 'child', 'stage', 'child']);
  controller.flushRender([root, child]);
  assert.equal(renders.length, 4);

  controller.reset();
  assert.equal(stage.scaleMode, 'showAll');
  assert.equal(stage.align, '');
  assert.equal(stage.quality, 'HIGH');
  assert.equal(stage.color, 0x336699);
  assert.equal(stage.mouseChildren, true);
  assert.equal(stage.tabChildren, true);
  assert.equal(stage.showDefaultContextMenu, true);
  assert.equal(stage.stageFocusRect, true);
});

test('flash.ui Keyboard, KeyLocation, KeyboardType, Mouse and MouseCursor contracts', () => {
  let mouseUpdates = 0;
  const { controller, keyboard } = setup({ onMouseChanged: () => mouseUpdates++ });
  const { Keyboard: HostKeyboard, Mouse: HostMouse } = controller;
  for (const EnumType of [StageScaleMode, StageAlign, StageDisplayState, StageQuality, Keyboard, HostKeyboard, KeyLocation, KeyboardType, HostMouse, MouseCursor]) {
    assert.throws(() => new EnumType(), TypeError);
  }
  assert.equal(HostKeyboard.A, 65);
  assert.equal(HostKeyboard.RED, 0x01000000);
  assert.equal(HostKeyboard.PLAY_PAUSE, 0x01000020);
  assert.equal(HostKeyboard.KEYNAME_UPARROW, 'Up');
  assert.equal(HostKeyboard.STRING_UPARROW, '\uf700');
  assert.equal(HostKeyboard.STRING_MODESWITCH, '\uf747');
  assert.equal(HostKeyboard.CharCodeStrings.length, 72);
  assert.equal(HostKeyboard.CharCodeStrings[0], 'Up');
  assert.equal(HostKeyboard.CharCodeStrings[71], 'ModeSw');
  assert.equal(HostKeyboard.capsLock, false);
  assert.equal(HostKeyboard.numLock, false);
  assert.equal(HostKeyboard.hasVirtualKeyboard, false);
  assert.equal(HostKeyboard.physicalKeyboardType, KeyboardType.ALPHANUMERIC);
  assert.equal(HostKeyboard.isAccessible(), false);
  assert.deepEqual([KeyLocation.STANDARD, KeyLocation.LEFT, KeyLocation.RIGHT, KeyLocation.NUM_PAD, KeyLocation.D_PAD], [0, 1, 2, 3, 4]);

  controller.attach();
  keyboard.send('keydown', { key: 'A', code: 'KeyA', getModifierState: name => name === 'CapsLock' });
  assert.equal(HostKeyboard.capsLock, true);
  assert.equal(HostKeyboard.numLock, false);

  assert.equal(HostMouse.cursor, MouseCursor.AUTO);
  assert.equal(HostMouse.supportsCursor, true);
  assert.equal(HostMouse.supportsNativeCursor, false);
  HostMouse.cursor = MouseCursor.HAND;
  assert.equal(HostMouse.cursor, 'hand');
  assert.deepEqual(controller.mouseState(), { cursor: 'hand', visible: true });
  HostMouse.hide();
  assert.deepEqual(controller.mouseState(), { cursor: 'hand', visible: false });
  HostMouse.show();
  assert.deepEqual(controller.mouseState(), { cursor: 'hand', visible: true });
  assert.equal(mouseUpdates, 3);
  assert.throws(() => { HostMouse.cursor = 'crosshair'; }, err => err.name === 'ArgumentError');
  assert.throws(() => HostMouse.registerCursor('custom', {}), TypeError);
  assert.throws(() => HostMouse.unregisterCursor(null), TypeError);
  const cursorData = new MouseCursorData();
  assert.equal(cursorData instanceof MouseCursorData, true);
  assert.equal(cursorData.data, null);
  assert.deepEqual([cursorData.hotSpot.x, cursorData.hotSpot.y], [0, 0]);
  assert.equal(cursorData.frameRate, 0);
  const fakeBmp = { width: 16, height: 16 };
  const NeoFlashStage = require('../stage.js');
  NeoFlashStage.setStageAdapters({ isBitmapData: v => Boolean(v && typeof v.width === 'number'), isPoint: v => Boolean(v && Number.isFinite(v.x) && Number.isFinite(v.y)), isRectangle: v => Boolean(v && Number.isFinite(v.width) && Number.isFinite(v.height)) });
  cursorData.data = [fakeBmp];
  cursorData.hotSpot = { x: 4, y: 5 };
  cursorData.frameRate = 12;
  assert.equal(cursorData.data.length, 1);
  assert.deepEqual([cursorData.hotSpot.x, cursorData.hotSpot.y], [4, 5]);
  assert.equal(cursorData.frameRate, 12);
  HostMouse.registerCursor('custom', cursorData);
  HostMouse.cursor = 'custom';
  assert.equal(HostMouse.cursor, 'custom');
  HostMouse.unregisterCursor('custom');
  assert.equal(HostMouse.cursor, 'auto');

  const { stage, root, child } = setup({ allowsFullScreen: true, allowsFullScreenInteractive: true, getStageContentSize: () => ({ width: 320, height: 180 }) });
  assert.equal(stage.width, 320);
  assert.equal(stage.height, 180);
  assert.throws(() => { stage.width = 400; }, err => err.name === 'IllegalOperationError' && err.errorID === 2071);
  assert.throws(() => { stage.height = 300; }, err => err.name === 'IllegalOperationError' && err.errorID === 2071);
  assert.throws(() => stage.textSnapshot, err => err.name === 'IllegalOperationError' && err.errorID === 2071);
  assert.equal(stage.wmodeGPU, false);
  assert.equal(stage.browserZoomFactor, 1);
  assert.equal(stage.colorCorrection, 'default');
  stage.colorCorrection = 'on';
  assert.equal(stage.colorCorrection, 'on');
  assert.equal(stage.colorCorrectionSupport, 'unsupported');
  assert.equal(stage.isFocusInaccessible(), false);
  stage.fullScreenSourceRect = { x: 10, y: 20, width: 100, height: 80 };
  assert.deepEqual([stage.fullScreenSourceRect.x, stage.fullScreenSourceRect.y, stage.fullScreenSourceRect.width, stage.fullScreenSourceRect.height], [10, 20, 100, 80]);
  stage.fullScreenSourceRect = null;
  assert.equal(stage.fullScreenSourceRect, null);
  assert.throws(() => { stage.mouseLock = true; }, err => err.name === 'IllegalOperationError');
  const fsEvents = [], fsAccepted = [], leaveEvents = [], resizeEvents = [], focusDirections = [], frameOrder = [];
  stage.addEventListener('fullScreen', e => fsEvents.push([e.fullScreen, e.interactive, e.clone().fullScreen, e.toString().includes('FullScreenEvent')]));
  stage.addEventListener('fullScreenInteractiveAccepted', e => fsAccepted.push([e.fullScreen, e.interactive]));
  stage.addEventListener(Events.Event.MOUSE_LEAVE, () => leaveEvents.push('leave'));
  stage.addEventListener(Events.Event.RESIZE, () => resizeEvents.push([stage.stageWidth, stage.stageHeight]));
  child.addEventListener(Events.FocusEvent.FOCUS_IN, e => focusDirections.push(e.direction));
  root.addEventListener(Events.Event.ENTER_FRAME, () => frameOrder.push('enterFrame'));
  root.addEventListener(Events.Event.FRAME_CONSTRUCTED, () => frameOrder.push('frameConstructed'));
  root.addEventListener(Events.Event.EXIT_FRAME, () => frameOrder.push('exitFrame'));
  stage.fullScreenSourceRect = { x: 10, y: 20, width: 640, height: 360 };
  stage.displayState = StageDisplayState.FULL_SCREEN_INTERACTIVE;
  assert.deepEqual([stage.stageWidth, stage.stageHeight], [640, 360]);
  stage.mouseLock = true;
  assert.equal(stage.mouseLock, true);
  stage.displayState = StageDisplayState.NORMAL;
  stage.fullScreenSourceRect = null;
  assert.equal(stage.mouseLock, false);
  assert.deepEqual(fsEvents, [[true, true, true, true], [false, true, false, true]]);
  assert.deepEqual(fsAccepted, [[true, true]]);
  stage.assignFocus(child, 'bottom');
  assert.equal(stage.focus, child);
  assert.deepEqual(focusDirections, ['bottom']);

  const extraA = { name: 'extraA' }, extraB = { name: 'extraB' };
  stage.addChild(extraA);
  stage.addChildAt(extraB, 0);
  assert.equal(stage.getChildAt(0), extraB);
  assert.equal(stage.getChildByName('extraA'), extraA);
  assert.equal(stage.getChildIndex(extraA), 1);
  assert.equal(stage.contains(extraA), true);
  stage.swapChildren(extraA, extraB);
  assert.equal(stage.getChildAt(0), extraA);
  stage.swapChildrenAt(0, 1);
  assert.equal(stage.getChildAt(0), extraB);
  stage.setChildIndex(extraA, 0);
  assert.equal(stage.getChildAt(0), extraA);
  assert.equal(stage.removeChildAt(0), extraA);
  assert.equal(stage.removeChild(extraB), extraB);

  controller.reset();
  assert.equal(HostMouse.cursor, 'auto');
  assert.equal(HostKeyboard.capsLock, false);
});

test('plain interactive clicks never draw focus-rect chrome while keyboard focus and explicit focusRect still do (T-214)', async () => {
  const fs = require('node:fs');
  const vm = require('node:vm');
  const { resolve } = require('node:path');
  const root = resolve(__dirname, '../..');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const context = vm.createContext({ TextEncoder, TextDecoder, WebAssembly, console, URL, Request, Response });
  vm.runInContext(fs.readFileSync(resolve(root, 'target/web-runtime/neoflash_web.js'), 'utf8'), context);
  context.wasmBytes = fs.readFileSync(resolve(root, 'target/web-runtime/neoflash_web_bg.wasm'));
  const wasm = await vm.runInContext('NeoFlashWasm({module_or_path:wasmBytes}).then(()=>NeoFlashWasm)', context);
  const project = JSON.parse(fs.readFileSync(resolve(root, 'examples/graphics-and-filters/display-family.nflash'), 'utf8'));
  project.sources = [];
  delete project.document_class;
  for (const sym of project.symbols) {
    delete sym.class_name;
    sym.timeline.frame_scripts = [];
    for (const layer of sym.timeline.layers) {
      for (const kf of layer.keyframes) {
        delete kf.script;
        delete kf.actions;
        kf.scripts = [];
        for (const el of kf.elements) el.scripts = [];
      }
    }
  }
  const player = new wasm.WebPlayer(JSON.stringify(project));
  player.scripts_json();
  player.runtime_scripts_json?.();
  const { host } = createRuntimeHost(root, player, [], { project });
  const rootClip = host.proxyFor([]), btn = rootClip.widget, stage = rootClip.stage;

  // 1. Mouse pointerdown focuses btn for events, but focusReason is 'mouse' -> NO #ffcc00 focus box!
  host.stage().handlePointer('pointerdown', { clientX: 50, clientY: 60, button: 0, buttons: 1 }, btn);
  assert.equal(stage.focus, btn);
  assert.equal(host.stage().focusReason(), 'mouse');
  assert.equal(host.display().as2FocusBounds(), null, 'mouse pointer click on plain interactive clip must never draw focus rectangle');

  // 2. Default AS3 programmatic stage.focus = btn without focusRect=true -> NO #ffcc00 focus box!
  stage.focus = null;
  stage.focus = btn;
  assert.equal(host.stage().focusReason(), 'programmatic');
  assert.equal(host.display().as2FocusBounds(), null, 'plain programmatic focus without focusRect opt-in does not draw focus rectangle');

  // 3. Keyboard Tab focus ('key') DOES draw focus rectangle when stageFocusRect is true
  host.stage().changeFocus(btn, 'key', {});
  assert.equal(host.stage().focusReason(), 'key');
  const keyBounds = host.display().as2FocusBounds();
  assert.ok(keyBounds && keyBounds.width > 0 && keyBounds.height > 0, 'keyboard focus shows focus bounds');

  // 4. Subsequent mouse click on the same object clears keyboard focus chrome immediately
  host.stage().handlePointer('pointerdown', { clientX: 50, clientY: 60, button: 0, buttons: 1 }, btn);
  assert.equal(host.stage().focusReason(), 'mouse');
  assert.equal(host.display().as2FocusBounds(), null, 'mouse click on already-focused object hides keyboard focus ring');

  // 5. Explicit focusRect = true with programmatic focus shows focus bounds
  btn.focusRect = true;
  stage.focus = null;
  stage.focus = btn;
  const explicitBounds = host.display().as2FocusBounds();
  assert.ok(explicitBounds && explicitBounds.width > 0 && explicitBounds.height > 0, 'explicit focusRect=true shows focus bounds on programmatic focus');
});

test('computeStageLayout matches Rust ScriptAS2Stage across all 4 scaleModes, all 9 Stage.align anchors, and fullScreenSourceRect (T-245)', async () => {
  const fs = require('node:fs');
  const vm = require('node:vm');
  const { resolve } = require('node:path');
  const root = resolve(__dirname, '../..');
  const context = vm.createContext({ TextEncoder, TextDecoder, WebAssembly, console, URL, Request, Response });
  vm.runInContext(fs.readFileSync(resolve(root, 'target/web-runtime/neoflash_web.js'), 'utf8'), context);
  context.wasmBytes = fs.readFileSync(resolve(root, 'target/web-runtime/neoflash_web_bg.wasm'));
  const wasm = await vm.runInContext('NeoFlashWasm({module_or_path:wasmBytes}).then(()=>NeoFlashWasm)', context);

  const modes = ['showAll', 'noScale', 'exactFit', 'noBorder'];
  const aligns = ['', 'T', 'B', 'L', 'R', 'TL', 'TR', 'BL', 'BR'];
  const core = new wasm.ScriptAS2Stage(800, 600);
  try {
    for (const mode of modes) {
      core.command(JSON.stringify({ op: 'set', name: 'scaleMode', value: mode }));
      for (const align of aligns) {
        core.command(JSON.stringify({ op: 'set', name: 'align', value: align }));
        const rust = JSON.parse(core.command(JSON.stringify({ op: 'layout', width: 1280, height: 900, fullscreen: false })));
        const js = computeStageLayout(800, 600, 1280, 900, { scaleMode: mode, align, fullscreen: false });
        for (const key of ['scale', 'scaleY', 'stageWidth', 'stageHeight', 'left', 'top', 'originX', 'originY', 'spaceWidth', 'spaceHeight', 'logicalWidth', 'logicalHeight']) {
          assert.ok(Math.abs(js[key] - rust[key]) < 1e-9, `mode=${mode} align='${align}' key=${key}: js=${js[key]} rust=${rust[key]}`);
        }
      }
    }

    // Verify noScale originX/originY explicitly for Center, TopLeft, and BottomRight
    const centerNoScale = computeStageLayout(800, 600, 1200, 800, { scaleMode: 'noScale', align: '' });
    assert.deepEqual([centerNoScale.originX, centerNoScale.originY, centerNoScale.logicalWidth, centerNoScale.logicalHeight], [200, 100, 1200, 800]);
    const tlNoScale = computeStageLayout(800, 600, 1200, 800, { scaleMode: 'noScale', align: 'TL' });
    assert.deepEqual([tlNoScale.originX, tlNoScale.originY], [0, 0]);
    const brNoScale = computeStageLayout(800, 600, 1200, 800, { scaleMode: 'noScale', align: 'BR' });
    assert.deepEqual([brNoScale.originX, brNoScale.originY], [400, 200]);

    // Verify fullScreenSourceRect parity when fullscreen=true
    const rect = { x: 100, y: 50, width: 400, height: 300 };
    core.command(JSON.stringify({ op: 'set', name: 'fullScreenSourceRect', value: rect }));
    const rustFs = JSON.parse(core.command(JSON.stringify({ op: 'layout', width: 1600, height: 900, fullscreen: true })));
    const jsFs = computeStageLayout(800, 600, 1600, 900, { scaleMode: 'showAll', align: 'TL', fullscreen: true, fullScreenSourceRect: rect });
    for (const key of ['scale', 'scaleY', 'stageWidth', 'stageHeight', 'left', 'top', 'originX', 'originY', 'logicalWidth', 'logicalHeight']) {
      assert.ok(Math.abs(jsFs[key] - rustFs[key]) < 1e-9, `fullscreen sourceRect key=${key}: js=${jsFs[key]} rust=${rustFs[key]}`);
    }
  } finally {
    core.free();
  }
});

test('syncAccessibilityOverlay synchronizes deterministic tabIndex read order, role, aria-label, aria-description, aria-live, and aria-hidden while keeping pointer and keyboard focus distinct (T-234)', () => {
  const { controller, root, child } = setup();

  const statusAcc = new AccessibilityProperties();
  statusAcc.name = 'Live Score Banner';
  statusAcc.description = 'Updates when score changes';
  statusAcc.role = 'status';
  statusAcc.live = 'polite';

  const playAcc = new AccessibilityProperties();
  playAcc.name = 'Start Mission';
  playAcc.description = 'Launches the campaign';
  playAcc.role = 'button';
  playAcc.shortcut = 'Enter';

  const bgAcc = new AccessibilityProperties();
  bgAcc.name = 'Decorative Clouds';
  bgAcc.silent = true;

  child.accessibilityProperties = playAcc;
  child.tabIndex = 1;
  child.x = 40;
  child.y = 120;
  child.width = 140;
  child.height = 44;

  root.accessibilityProperties = statusAcc;
  root.tabIndex = 2;
  root.x = 40;
  root.y = 20;
  root.width = 240;
  root.height = 32;

  const silentDeco = {
    id: 'deco-clouds',
    accessibilityProperties: bgAcc,
    tabIndex: 1,
    x: 0,
    y: 0,
    width: 800,
    height: 600,
  };

  const overlayRoot = {
    attrs: {},
    children: [],
    setAttribute(k, v) {
      this.attrs[k] = String(v);
    },
  };

  // 1. Mouse pointer interaction focuses `child` with focusReason === 'mouse' (not keyboard focus ring)
  controller.handlePointer('pointerdown', { clientX: 50, clientY: 130, button: 0, buttons: 1 }, child);
  assert.equal(controller.focusReason(), 'mouse');

  const firstSync = controller.syncAccessibilityOverlay(overlayRoot, [root, silentDeco, child]);
  assert.deepEqual(firstSync.diagnostics, []);
  assert.equal(overlayRoot.children.length, 3);
  assert.deepEqual(
    overlayRoot.children.map(el => [
      el.getAttribute('aria-label'),
      el.getAttribute('role'),
      el.tabIndex,
      el.getAttribute('data-reading-order'),
      el.getAttribute('aria-hidden'),
    ]),
    [
      ['Start Mission', 'button', 1, '1', 'false'],
      ['Live Score Banner', 'status', 2, '2', 'false'],
      ['Decorative Clouds', 'group', -1, '0', 'true'],
    ],
  );
  assert.equal(overlayRoot.children[0].getAttribute('aria-description'), 'Launches the campaign');
  assert.equal(overlayRoot.children[0].getAttribute('aria-keyshortcuts'), 'Enter');
  assert.equal(overlayRoot.children[0].getAttribute('data-focus-reason'), 'mouse');
  assert.equal(overlayRoot.children[0].getAttribute('data-keyboard-focus-ring'), 'false');
  assert.equal(overlayRoot.children[1].getAttribute('aria-live'), 'polite');

  // Stable placements retain their exact DOM nodes across render-loop synchronizations so
  // keyboard focus and assistive-technology state are not reset every animation frame.
  playAcc.name = 'Start Mission Now';
  const stableSync = controller.syncAccessibilityOverlay(overlayRoot, [root, silentDeco, child]);
  assert.equal(stableSync.elements[0], firstSync.elements[0]);
  assert.equal(stableSync.elements[1], firstSync.elements[1]);
  assert.equal(stableSync.elements[2], firstSync.elements[2]);
  assert.equal(stableSync.elements[0].getAttribute('aria-label'), 'Start Mission Now');
  playAcc.name = 'Start Mission';

  // Reusing an authored ID for a new runtime lifetime must create a fresh node instead of
  // transferring focus/state from the retired placement.
  const replacementChild = { ...child, id: child.id, accessibilityProperties: playAcc };
  const replacementSync = controller.syncAccessibilityOverlay(overlayRoot, [root, silentDeco, replacementChild]);
  assert.notEqual(replacementSync.elements[0], firstSync.elements[0]);
  assert.equal(replacementSync.elements[1], firstSync.elements[1]);

  // Runtime snapshots are decoded into fresh JS objects every frame. A stable lifetime token
  // therefore preserves a node, while a new runtime generation with the same authored ID retires it.
  const runtimeLifetimeA = { ...child, target: 'runtime-a11y:child:17', id: 'runtime-child' };
  const lifetimeSyncA = controller.syncAccessibilityOverlay(overlayRoot, [runtimeLifetimeA]);
  const lifetimeSyncA2 = controller.syncAccessibilityOverlay(overlayRoot, [{ ...runtimeLifetimeA }]);
  assert.equal(lifetimeSyncA2.elements[0], lifetimeSyncA.elements[0]);
  const lifetimeSyncB = controller.syncAccessibilityOverlay(overlayRoot, [{ ...runtimeLifetimeA, target: 'runtime-a11y:child:18' }]);
  assert.notEqual(lifetimeSyncB.elements[0], lifetimeSyncA.elements[0]);

  // 2. Keyboard focus switches focusReason to 'key' without mutating authored AccessibilityProperties
  controller.changeFocus(child, 'key', {});
  assert.equal(controller.focusReason(), 'key');
  controller.syncAccessibilityOverlay(overlayRoot, [root, silentDeco, child]);
  assert.equal(overlayRoot.children[0].getAttribute('data-focus-reason'), 'key');
  assert.equal(overlayRoot.children[0].getAttribute('data-keyboard-focus-ring'), 'true');
  assert.equal(playAcc.name, 'Start Mission');

  // 3. Read-order conflict and gap diagnostics report duplicate and skipped tabIndex values
  const conflictDiagnostics = controller.validateAccessibilityReadOrder([
    { id: 'btn-a', name: 'Button A', tabIndex: 1 },
    { id: 'btn-b', name: 'Button B', tabIndex: 1 },
    { id: 'btn-c', name: 'Button C', tabIndex: 4 },
  ]);
  assert.equal(conflictDiagnostics.length, 2);
  assert.match(conflictDiagnostics[0], /conflict: tabIndex 1/i);
  assert.match(conflictDiagnostics[1], /gap: missing tabIndex 2\.\.3/i);

  // The authored-entry adapter supplies both render modes with live runtime text and independent
  // reading/tab order; extension flags survive without inventing a focus stop for static content.
  const textTarget={text:'Ready',tabEnabled:false},buttonTarget={tabEnabled:true};
  const project={root:'scene',symbols:[{id:'scene',timeline:{layers:[{visible:true,keyframes:[{frame:0,elements:[
    {id:'status',name:'statusField',kind:{type:'text_box',text:'Booting',format:{fieldOptions:{field_type:'input'}}}},
    {id:'play',name:'playButton',kind:{type:'rectangle',width:40,height:20},accessibility:{role:'button',name:'Play',tab_order:2}},
  ],extended_accessibility:[
    {element_id:'status',live:'polite',reading_order:4},
    {element_id:'play',role:'link',force_simple:true,no_auto_labeling:true,shortcut:'Enter',reading_order:1},
  ]}]}]}}]};
  const options={resolveTarget:element=>element.id==='status'?textTarget:buttonTarget};
  let entries=collectProjectAccessibilityEntries(project,0,options);
  const status=entries.find(entry=>entry.id==='status'),play=entries.find(entry=>entry.id==='play');
  assert.equal(status.role,'textbox');assert.equal(status.ariaLabel,'Ready');assert.equal(status.ariaLive,'polite');assert.equal(status.tabEnabled,false);
  assert.equal(status.readingOrder,4);assert.equal(status.tabIndex,undefined,'reading order is not a keyboard focus opt-in');
  assert.equal(play.role,'link');assert.equal(play.roleOverride,true);assert.equal(play.forceSimple,true);assert.equal(play.noAutoLabeling,true);assert.equal(play.tabIndex,2);assert.equal(play.readingOrder,1);
  textTarget.text='Saved';entries=collectProjectAccessibilityEntries(project,0,options);assert.equal(entries.find(entry=>entry.id==='status').ariaLabel,'Saved');
  textTarget.visible=false;assert.equal(collectProjectAccessibilityEntries(project,0,options).some(entry=>entry.id==='status'),false);
});

test('Stage quality, wmodeGPU, colorCorrection/colorCorrectionSupport, mouseLock Pointer Lock deltas, and MouseCursorData PNG/animated CSS cursors', async () => {
  const NeoFlashStage = require('../stage.js');
  const docListeners = new Map();
  let pointerLockElement = null, pointerLockRequests = 0, pointerLockExits = 0;
  const mockDoc = {
    get pointerLockElement() { return pointerLockElement; },
    addEventListener(type, fn) { if (!docListeners.has(type)) docListeners.set(type, []); docListeners.get(type).push(fn); },
    removeEventListener(type, fn) { if (docListeners.has(type)) docListeners.set(type, docListeners.get(type).filter(x => x !== fn)); },
    exitPointerLock() {
      pointerLockExits++;
      pointerLockElement = null;
      for (const fn of docListeners.get('pointerlockchange') || []) fn();
    },
  };
  const canvasListeners = new Map();
  const canvasAttrs = {};
  const mockCanvas = {
    style: {},
    dataset: {},
    ownerDocument: mockDoc,
    setAttribute(k, v) { canvasAttrs[k] = String(v); },
    getAttribute(k) { return canvasAttrs[k] ?? null; },
    removeAttribute(k) { delete canvasAttrs[k]; },
    addEventListener(t, fn) { if (!canvasListeners.has(t)) canvasListeners.set(t, []); canvasListeners.get(t).push(fn); },
    removeEventListener(t, fn) { if (canvasListeners.has(t)) canvasListeners.set(t, canvasListeners.get(t).filter(x => x !== fn)); },
    requestPointerLock() {
      pointerLockRequests++;
      pointerLockElement = mockCanvas;
      for (const fn of docListeners.get('pointerlockchange') || []) fn();
    },
  };
  const viewportAttrs = {};
  const mockViewport = {
    style: {},
    dataset: {},
    ownerDocument: mockDoc,
    setAttribute(k, v) { viewportAttrs[k] = String(v); },
    getAttribute(k) { return viewportAttrs[k] ?? null; },
    removeAttribute(k) { delete viewportAttrs[k]; },
    addEventListener() {},
    removeEventListener() {},
  };
  const mockCtx = {
    imageSmoothingEnabled: true,
    imageSmoothingQuality: 'medium',
    getContextAttributes: () => ({ colorSpace: 'display-p3' }),
  };

  let qualityChanges = 0, colorCorrectionChanges = 0, mouseChanges = 0;
  const { stage, controller } = setup({
    canvas: mockCanvas,
    viewport: mockViewport,
    context: mockCtx,
    wmode: 'gpu',
    allowsFullScreen: true,
    allowsFullScreenInteractive: true,
    onQualityChanged: () => qualityChanges++,
    onColorCorrectionChanged: () => colorCorrectionChanges++,
    onMouseChanged: () => mouseChanges++,
  });

  // 1. wmodeGPU & GPU layer promotion
  assert.equal(stage.wmodeGPU, true);
  assert.equal(mockCanvas.style.willChange, 'transform');
  assert.equal(mockCanvas.dataset.wmodeGpu, 'true');
  assert.throws(() => { 'use strict'; stage.wmodeGPU = false; }, TypeError);

  // 2. Stage.quality updates Canvas smoothing + CSS imageRendering + notifies host
  stage.quality = StageQuality.LOW;
  assert.equal(stage.quality, 'LOW');
  assert.equal(mockCtx.imageSmoothingEnabled, false);
  assert.equal(mockCanvas.style.imageRendering, 'pixelated');
  stage.quality = StageQuality.MEDIUM;
  assert.equal(mockCtx.imageSmoothingEnabled, true);
  assert.equal(mockCtx.imageSmoothingQuality, 'low');
  stage.quality = StageQuality.HIGH_16X16_LINEAR;
  assert.equal(stage.quality, '16X16LINEAR');
  assert.equal(mockCtx.imageSmoothingEnabled, true);
  assert.equal(mockCtx.imageSmoothingQuality, 'high');
  assert.ok(qualityChanges >= 3);
  assert.throws(() => { stage.quality = 'INVALID_QUALITY'; }, err => err.name === 'ArgumentError');

  // 3. Stage.colorCorrectionSupport & Stage.colorCorrection
  assert.equal(stage.colorCorrectionSupport, 'defaultOn');
  stage.colorCorrection = 'off';
  assert.equal(stage.colorCorrection, 'off');
  assert.equal(mockCanvas.dataset.colorCorrection, 'off');
  assert.equal(mockCanvas.style.colorInterpolation, 'linearRGB');
  assert.equal(mockCanvas.style.filter, undefined, 'ColorCorrection.OFF must not inject synthetic CSS contrast/saturate filter');
  stage.colorCorrection = 'on';
  assert.equal(stage.colorCorrection, 'on');
  assert.equal(mockCanvas.dataset.colorCorrection, 'on');
  assert.equal(mockCanvas.style.colorInterpolation, 'sRGB');
  assert.ok(colorCorrectionChanges >= 2);
  assert.throws(() => { stage.colorCorrection = 'badMode'; }, err => err.name === 'ArgumentError');

  // 4. Stage.mouseLock engages/releases DOM Pointer Lock and routes relative movementX/movementY deltas
  controller.attach();
  const moveDeltas = [];
  stage.addEventListener(Events.MouseEvent.MOUSE_MOVE, e => moveDeltas.push([e.movementX, e.movementY, e.stageX, e.stageY]));
  stage.displayState = StageDisplayState.FULL_SCREEN_INTERACTIVE;
  stage.mouseLock = true;
  assert.equal(stage.mouseLock, true);
  assert.equal(pointerLockRequests, 1);
  assert.equal(mockDoc.pointerLockElement, mockCanvas);
  controller.handlePointer('pointermove', { clientX: 100, clientY: 100, movementX: 14, movementY: -9, button: 0, buttons: 0 }, stage);
  assert.ok(moveDeltas.length >= 1);
  assert.deepEqual([moveDeltas[0][0], moveDeltas[0][1]], [14, -9]);
  // Browser-initiated pointerlock release (e.g. Escape) syncs stage.mouseLock back to false
  mockDoc.exitPointerLock();
  assert.equal(stage.mouseLock, false);
  stage.mouseLock = true;
  assert.equal(stage.mouseLock, true);
  // pointerlockerror resets stage.mouseLock to false
  pointerLockElement = null;
  for (const fn of docListeners.get('pointerlockerror') || []) fn();
  assert.equal(stage.mouseLock, false, 'pointerlockerror resets Stage.mouseLock to false');
  stage.mouseLock = true;
  assert.equal(stage.mouseLock, true);
  stage.mouseLock = false;
  assert.equal(pointerLockExits, 2);

  // 5. Mouse.supportsNativeCursor + MouseCursorData multi-frame PNG data-URI CSS cursor & animation
  const { Mouse: HostMouse } = controller;
  assert.equal(HostMouse.supportsNativeCursor, true);
  NeoFlashStage.setStageAdapters({
    isBitmapData: v => Boolean(v && Array.isArray(v.rgba) && v.width > 0 && v.height > 0),
    isPoint: v => Boolean(v && Number.isFinite(v.x) && Number.isFinite(v.y)),
    makePoint: (x, y) => ({ x, y }),
    encodeCursorPng: null,
  });
  const frameRed = { width: 2, height: 2, getPixelsRgba: () => new Uint8Array([255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]), rgba: [255, 0, 0, 255] };
  const frameBlue = { width: 2, height: 2, getPixelsRgba: () => new Uint8Array([0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255]), rgba: [0, 0, 255, 255] };
  const animCursor = new MouseCursorData();
  animCursor.data = [frameRed, frameBlue];
  animCursor.hotSpot = { x: 1, y: 1 };
  animCursor.frameRate = 40;
  HostMouse.registerCursor('pulse', animCursor);
  HostMouse.cursor = 'pulse';
  const cssFrame0 = controller.cursorCss();
  assert.match(cssFrame0, /^url\("data:image\/png;base64,[A-Za-z0-9+/=]+"\) 1 1, auto$/);
  const pngBytes0 = Buffer.from(/base64,([A-Za-z0-9+/=]+)/.exec(cssFrame0)[1], 'base64');
  assert.deepEqual([...pngBytes0.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const prevMouseChanges = mouseChanges;
  let cssFrame1 = cssFrame0;
  const deadline = Date.now() + 250;
  while (cssFrame1 === cssFrame0 && Date.now() < deadline) {
    await new Promise(r => setTimeout(r, 8));
    cssFrame1 = controller.cursorCss();
  }
  assert.notEqual(cssFrame1, cssFrame0, 'animated MouseCursorData advances PNG cursor frames at frameRate');
  assert.ok(mouseChanges > prevMouseChanges);
  HostMouse.unregisterCursor('pulse');
  assert.equal(HostMouse.cursor, 'auto');
  assert.equal(controller.cursorCss(), null);
  controller.dispose();
});

test('T-419: Stage ContextMenu, AS2 System.IME DOM composition, IIMEClient, and AccessibilityImplementation ARIA child overlay work end-to-end', async () => {
  const path = require('node:path');
  const root = path.resolve(__dirname, '../..');
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const NeoFlashEvents = require('../events.js');
  const NeoFlashStage = require('../stage.js');
  const NeoFlashAS2Platform = require('../as2-platform.js');

  function createMiniDom() {
    const makeEl = tag => {
      const attrs = new Map();
      const listeners = new Map();
      const children = [];
      return {
        tagName: String(tag).toUpperCase(),
        type: 'text',
        value: '',
        disabled: false,
        readOnly: false,
        tabIndex: -1,
        textContent: '',
        style: {},
        dataset: {},
        children,
        parentElement: null,
        ownerDocument: null,
        setAttribute(k, v) {
          const s = String(v);
          attrs.set(String(k), s);
          if (k === 'tabindex') this.tabIndex = Number(s);
        },
        getAttribute(k) { return attrs.has(String(k)) ? attrs.get(String(k)) : null; },
        removeAttribute(k) { attrs.delete(String(k)); },
        appendChild(ch) { ch.parentElement = this; children.push(ch); return ch; },
        insertBefore(node, ref) {
          const oldIdx = children.indexOf(node);
          if (oldIdx >= 0) children.splice(oldIdx, 1);
          node.parentElement = this;
          const refIdx = ref ? children.indexOf(ref) : -1;
          if (refIdx >= 0) children.splice(refIdx, 0, node);
          else children.push(node);
          return node;
        },
        removeChild(ch) {
          const idx = children.indexOf(ch);
          if (idx >= 0) { children.splice(idx, 1); ch.parentElement = null; }
          return ch;
        },
        remove() { if (this.parentElement) this.parentElement.removeChild(this); },
        querySelectorAll(sel) {
          if (sel === '[role="menuitem"]') return children.filter(c => c.getAttribute('role') === 'menuitem');
          if (sel === '[role="separator"]') return children.filter(c => c.getAttribute('role') === 'separator');
          return children.slice();
        },
        addEventListener(type, fn) {
          const list = listeners.get(type) || [];
          list.push(fn);
          listeners.set(type, list);
        },
        removeEventListener(type, fn) {
          const list = listeners.get(type) || [];
          const idx = list.indexOf(fn);
          if (idx >= 0) list.splice(idx, 1);
        },
        dispatchEvent(ev) {
          ev.target ??= this;
          for (const fn of [...(listeners.get(ev.type) || [])]) fn(ev);
          return !ev.defaultPrevented;
        },
        click() {
          if (this.disabled || attrs.get('aria-disabled') === 'true') return;
          this.dispatchEvent({ type: 'click', target: this });
        },
        focus() {
          if (attrs.get('aria-disabled') === 'true') return;
          doc.activeElement = this;
          this.dispatchEvent({ type: 'focus', target: this });
        },
      };
    };
    const docListeners = new Map();
    const doc = {
      body: null,
      documentElement: null,
      activeElement: null,
      createElement(tag) {
        const el = makeEl(tag);
        el.ownerDocument = doc;
        return el;
      },
      addEventListener(type, fn) {
        const list = docListeners.get(type) || [];
        list.push(fn);
        docListeners.set(type, list);
      },
      removeEventListener(type, fn) {
        const list = docListeners.get(type) || [];
        const idx = list.indexOf(fn);
        if (idx >= 0) list.splice(idx, 1);
      },
      dispatchEvent(ev) {
        for (const fn of [...(docListeners.get(ev.type) || [])]) fn(ev);
      },
    };
    doc.documentElement = doc.createElement('html');
    doc.body = doc.createElement('body');
    const viewport = doc.createElement('div');
    const canvas = doc.createElement('canvas');
    const overlay = doc.createElement('div');
    viewport.appendChild(canvas);
    viewport.appendChild(overlay);
    doc.body.appendChild(viewport);
    return { doc, viewport, canvas, overlay };
  }

  const dom = createMiniDom();
  NeoFlashStage.setStageAdapters({
    makePoint: (x, y) => ({ x, y }),
    isPoint: v => Boolean(v && Number.isFinite(v.x) && Number.isFinite(v.y)),
    makeRectangle: (x, y, width, height) => ({ x, y, width, height }),
    isRectangle: v => Boolean(v && Number.isFinite(v.width) && Number.isFinite(v.height)),
  });

  const as2Platform = NeoFlashAS2Platform.create(runtimeWasm, {
    global: { navigator: { language: 'ja-JP', platform: 'MacIntel' }, screen: { width: 1280, height: 800, colorDepth: 24 }, CompositionEvent: function CompositionEvent() {} },
    document: dom.doc,
  });

  const hub = NeoFlashEvents.create({ alive: () => true });
  const stageCtrl = NeoFlashStage.create({
    events: hub,
    width: 800,
    height: 600,
    canvas: dom.canvas,
    viewport: dom.viewport,
    keyboardTarget: dom.viewport,
  });
  stageCtrl.attach();

  try {
    // 1. AS2 System.IME (all 18 declarations: constants, get/setEnabled, get/setConversionMode,
    // setCompositionString, doConversion, addListener, removeListener, onIMEComposition on DOM compositionend)
    const as2Ime = as2Platform.System.IME;
    assert.equal(as2Ime.ALPHANUMERIC_FULL, 'ALPHANUMERIC_FULL');
    assert.equal(as2Ime.ALPHANUMERIC_HALF, 'ALPHANUMERIC_HALF');
    assert.equal(as2Ime.CHINESE, 'CHINESE');
    assert.equal(as2Ime.JAPANESE_HIRAGANA, 'JAPANESE_HIRAGANA');
    assert.equal(as2Ime.JAPANESE_KATAKANA_FULL, 'JAPANESE_KATAKANA_FULL');
    assert.equal(as2Ime.JAPANESE_KATAKANA_HALF, 'JAPANESE_KATAKANA_HALF');
    assert.equal(as2Ime.KOREAN, 'KOREAN');
    assert.equal(as2Ime.UNKNOWN, 'UNKNOWN');
    assert.equal(as2Ime.getEnabled(), true);
    assert.equal(as2Ime.getConversionMode(), 'ALPHANUMERIC_HALF');
    assert.equal(as2Ime.setConversionMode(as2Ime.KOREAN), true);
    assert.equal(as2Ime.getConversionMode(), 'KOREAN');
    assert.equal(as2Ime.setConversionMode('NOT_A_MODE'), false);

    const as2Compositions = [];
    const listener = { onIMEComposition(str) { as2Compositions.push(str); } };
    assert.equal(as2Ime.addListener(listener), true);
    assert.equal(as2Ime.setCompositionString('한글'), true);
    assert.equal(as2Ime.doConversion(), true);
    dom.doc.dispatchEvent({ type: 'compositionend', data: '서울' });
    assert.deepEqual(as2Compositions, ['한글', '서울']);
    assert.equal(as2Ime.setEnabled(false), true);
    dom.doc.dispatchEvent({ type: 'compositionend', data: '무시' });
    assert.equal(as2Compositions.length, 2, 'disabled System.IME suppresses compositionend broadcast');
    assert.equal(as2Ime.setEnabled(true), true);
    assert.equal(as2Ime.removeListener(listener), true);
    dom.doc.dispatchEvent({ type: 'compositionend', data: '부산' });
    assert.equal(as2Compositions.length, 2, 'removeListener stops onIMEComposition delivery');

    // 2. Stage ContextMenu (items, numItems, addItemAt, getItemAt, getItemIndex, containsItem,
    // removeItemAt, removeAllItems, display, clipboardMenu/clipboardItems Event.CUT..SELECT_ALL)
    const { ContextMenu, ContextMenuItem, AccessibilityImplementation, CompositionAttributeRange } = NeoFlashStage;
    const menu = new ContextMenu();
    const item1 = new ContextMenuItem('First Action');
    const item2 = new ContextMenuItem('Second Action', true);
    menu.addItemAt(item1, 0);
    menu.addItemAt(item2, 1);
    assert.equal(menu.numItems, 2);
    assert.equal(menu.getItemAt(0), item1);
    assert.equal(menu.getItemIndex(item2), 1);
    assert.equal(menu.containsItem(item1), true);
    assert.throws(() => menu.addItemAt(new ContextMenuItem('X'), 3), RangeError);
    assert.throws(() => menu.getItemAt(2), RangeError);
    assert.equal(menu.removeItemAt(0), item1);
    assert.equal(menu.numItems, 1);
    menu.removeAllItems();
    assert.equal(menu.numItems, 0);
    menu.addItemAt(item1, 0);
    menu.clipboardMenu = true;
    menu.clipboardItems.copy = true;
    menu.clipboardItems.cut = true;
    menu.clipboardItems.paste = true;
    menu.clipboardItems.clear = true;
    menu.clipboardItems.selectAll = true;

    const focusBox = {
      contextMenu: menu,
      text: 'Stage Text',
      selectionBeginIndex: 0,
      selectionEndIndex: 5,
    };
    Object.assign(focusBox, hub.methods(focusBox));
    const seenClipEvents = [];
    for (const t of ['cut', 'copy', 'paste', 'clear', 'selectAll']) {
      focusBox.addEventListener(t, ev => seenClipEvents.push(ev.type));
    }
    let menuSelected = 0;
    let itemSelected = 0;
    menu.addEventListener('menuSelect', () => { menuSelected++; });
    item1.addEventListener('menuItemSelect', () => { itemSelected++; });

    stageCtrl.changeFocus(focusBox);
    menu.display(stageCtrl.stage, 30, 40);
    assert.equal(menuSelected, 1);
    let menuDom = stageCtrl.getActiveContextMenu();
    assert.ok(menuDom);
    menuDom.querySelectorAll('[role="menuitem"]').find(b => b.textContent === 'First Action').click();
    assert.equal(itemSelected, 1);

    for (const label of ['Copy', 'Cut', 'Paste', 'Select All', 'Clear']) {
      stageCtrl.openContextMenu({ clientX: 15, clientY: 25 }, focusBox);
      menuDom = stageCtrl.getActiveContextMenu();
      menuDom.querySelectorAll('[role="menuitem"]').find(b => b.textContent === label).click();
    }
    assert.deepEqual(seenClipEvents, ['copy', 'cut', 'paste', 'selectAll', 'clear']);

    // 3. Stage IIMEClient + CompositionAttributeRange DOM composition round-trip
    const car = new CompositionAttributeRange(0, 2, true, false);
    assert.equal(car.relativeStart, 0);
    assert.equal(car.relativeEnd, 2);
    assert.equal(car.selected, true);
    assert.equal(car.converted, false);

    let imeBuf = '';
    const imeCalls = [];
    const imeClientObj = {
      x: 12,
      y: 18,
      compositionStartIndex: 0,
      compositionEndIndex: 0,
      selectionAnchorIndex: 0,
      selectionActiveIndex: 0,
      verticalTextLayout: false,
      updateComposition(txt, attrs, s, e) { imeCalls.push(['update', txt, attrs.length, s, e]); },
      confirmComposition(txt) { imeBuf += txt || ''; imeCalls.push(['confirm', txt]); },
      getTextBounds() { return { x: 4, y: 6, width: 20, height: 16 }; },
      getTextInRange(s, e) { return imeBuf.slice(s, e); },
      selectRange(a, b) { imeCalls.push(['selectRange', a, b]); },
    };
    Object.assign(imeClientObj, hub.methods(imeClientObj));
    stageCtrl.changeFocus(imeClientObj);
    const hiddenImeInput = stageCtrl.imeInputElement();
    assert.ok(hiddenImeInput, 'Stage mounts hidden input for focused IIMEClient');
    hiddenImeInput.dispatchEvent({ type: 'compositionstart', data: 'か' });
    hiddenImeInput.dispatchEvent({ type: 'compositionupdate', data: 'かな' });
    hiddenImeInput.dispatchEvent({ type: 'compositionend', data: '仮名' });
    assert.equal(imeBuf, '仮名');
    assert.ok(imeCalls.some(c => c[0] === 'update' && c[1] === 'かな' && c[2] === 1));
    assert.ok(imeCalls.some(c => c[0] === 'confirm' && c[1] === '仮名'));

    // 4. Stage AccessibilityImplementation ARIA child projection & action/selection routing
    class CustomTreeAccImpl extends AccessibilityImplementation {
      constructor() {
        super();
        this.actions = [];
        this.selections = [];
      }
      get_accRole(childID) { return childID === 0 ? 0x23 : 0x24; } // tree / treeitem
      get_accState(childID) {
        if (childID === 0) return 0x00100000;
        if (childID === 1) return 0x00100000 | 0x00200000 | 0x00000002 | 0x00000200; // focusable, selectable, selected, expanded
        return 0x00000001; // child 2 disabled
      }
      get_accName(childID) { return childID === 0 ? 'Scene Tree' : `Node ${childID}`; }
      get_accValue(childID) { return childID === 1 ? 'Layer Root' : null; }
      get_accDefaultAction(childID) { return childID === 1 ? 'Expand' : null; }
      get_accFocus() { return 1; }
      get_accSelection() { return [1]; }
      getChildIDArray() { return [1, 2]; }
      accLocation(childID) { return { x: 8, y: childID * 22, width: 140, height: 20 }; }
      accDoDefaultAction(childID) { this.actions.push(childID); }
      accSelect(op, childID) { this.selections.push([op, childID]); }
    }
    const treeImpl = new CustomTreeAccImpl();
    const treeWidget = { id: 'sceneTree', x: 50, y: 80, width: 160, height: 100, accessibilityImplementation: treeImpl };
    const synced = stageCtrl.syncAccessibilityOverlay(dom.overlay, [treeWidget]);
    assert.equal(synced.elements.length, 3, 'host tree + 2 treeitem children');
    const [hostEl, child1El, child2El] = synced.elements;
    assert.equal(hostEl.getAttribute('role'), 'tree');
    assert.equal(hostEl.getAttribute('aria-label'), 'Scene Tree');
    assert.equal(hostEl.getAttribute('aria-activedescendant'), child1El.id);
    assert.equal(child1El.getAttribute('role'), 'treeitem');
    assert.equal(child1El.getAttribute('aria-label'), 'Node 1');
    assert.equal(child1El.getAttribute('aria-valuetext'), 'Layer Root');
    assert.equal(child1El.getAttribute('aria-selected'), 'true');
    assert.equal(child1El.getAttribute('aria-expanded'), 'true');
    assert.equal(child1El.style.left, '58px'); // 50 + 8
    assert.equal(child1El.style.top, '102px'); // 80 + 22
    assert.equal(child2El.getAttribute('aria-disabled'), 'true');

    child1El.focus();
    child1El.click();
    assert.deepEqual(treeImpl.actions, [1]);
    assert.ok(treeImpl.selections.some(s => s[0] === 0x01 && s[1] === 1));
    assert.ok(treeImpl.selections.some(s => s[0] === 0x02 && s[1] === 1));
    let receivedLabelRect = null;
    class AutoLabeledAccImpl extends AccessibilityImplementation {
      get_accRole() { return 0x2a; }
      isLabeledBy(rect) {
        receivedLabelRect = rect;
        return rect.x === 4 && rect.y === 6 && rect.width === 120 && rect.height === 18;
      }
    }
    const autoLabeled = stageCtrl.syncAccessibilityOverlay(dom.overlay, [
      {
        id: 'autoField',
        x: 50,
        y: 80,
        width: 160,
        height: 24,
        accessibilityImplementation: new AutoLabeledAccImpl(),
        labelCandidates: [{ text: 'Email Address', x: 4, y: 6, width: 120, height: 18 }],
      },
    ]);
    assert.deepEqual(receivedLabelRect, { x: 4, y: 6, width: 120, height: 18 });
    assert.equal(autoLabeled.elements[0].getAttribute('aria-label'), 'Email Address');
  } finally {
    stageCtrl.dispose();
    as2Platform.dispose();
  }
});
