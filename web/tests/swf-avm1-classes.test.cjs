// FP8 DoInitAction classes and the document-class bootstrap emitted by NeoFlash.
const assert = require('node:assert/strict');
const { resolve } = require('node:path');
const test = require('node:test');

const u16 = n => [n & 255, (n >>> 8) & 255];
const u32 = n => [...u16(n), ...u16(n >>> 16)];
const cstr = s => [...Buffer.from(s), 0];
const tag = (code, body = []) => [...u16((code << 6) | 63), ...u32(body.length), ...body];
const action = (code, body) => [code, ...u16(body.length), ...body];
const str = s => action(0x96, [0, ...cstr(s)]);
const int = n => action(0x96, [7, ...u32(n)]);
const get = s => [...str(s), 0x1c];
const member = (obj, k) => [...obj, ...str(k), 0x4e];
const write = (obj, k, v) => [...obj, ...str(k), ...v, 0x4f];
const fn = (name, body, args = []) => [
  ...action(0x9b, [...cstr(name), ...u16(args.length), ...args.flatMap(cstr), ...u16(body.length + 1)]),
  ...body, 0,
];

function documentSwf() {
  const self = get('this'), doc = get('Main'), base = get('Base'), iface = get('Named');
  const proto = member(doc, 'prototype'), baseProto = member(base, 'prototype');
  const call = (obj, method, arg) => [...(arg || []), ...int(arg ? 1 : 0), ...obj, ...str(method), 0x52];
  const key = get('Key');
  const inc = k => write(self, k, [...member(self, k), ...int(1), 0x47]);
  const callSuper = [...int(0), ...str('super'), 0x3d, 0x17];
  const init = [
    ...fn('Named', []),
    ...fn('loadMovie', [...str('local override'), 0x3e]),
    ...fn('Base', [
      ...callSuper,
      ...write(base, 'instances', [...member(base, 'instances'), ...int(1), 0x47]),
    ]),
    ...write(base, 'instances', int(0)),
    ...base, ...get('MovieClip'), 0x69, // extends
    ...iface, ...int(1), ...base, 0x2c, // implements
    ...write(baseProto, 'label', fn('', [...member(self, 'value'), 0x3e])),
    // Base.prototype.addProperty('value', getter, setter)
    ...fn('', write(self, 'raw', get('v')), ['v']),
    ...fn('', [...member(self, 'raw'), ...int(1), 0x47, 0x3e]),
    ...str('value'), ...int(3), ...baseProto, ...str('addProperty'), 0x52, 0x17,
    ...fn('Main', [
      ...callSuper,
      ...write(self, 'runs', [...member(self, 'runs'), ...int(1), 0x47]),
      ...write(self, 'value', int(41)),
      ...write(get('Stage'), 'width', int(9999)), // must not resize the host
      ...write(self, 'stageW', member(get('Stage'), 'width')),
      ...write(self, 'stageH', member(get('Stage'), 'height')),
    ]),
    ...doc, ...base, 0x69,
    ...write(proto, 'runs', int(0)),
    ...write(proto, 'rootRef', fn('', [...get('_root'), 0x3e])),
    ...write(proto, 'levelZero', fn('', [...get('_level0'), 0x3e])),
    ...write(proto, 'presses', int(0)),
    ...write(proto, 'mouseEvents', int(0)),
    ...write(proto, 'onKeyDown', fn('', [
      ...inc('presses'),
      ...write(self, 'keyCode', call(key, 'getCode')),
      ...write(self, 'rightDown', call(key, 'isDown', member(key, 'RIGHT'))),
    ])),
    ...write(proto, 'onKeyUp', fn('', write(self, 'rightUp', call(key, 'isDown', member(key, 'RIGHT'))))),
    ...write(proto, 'detachKey', fn('', [...call(key, 'removeListener', self), 0x3e])),
    ...write(proto, 'onMouseDown', fn('', inc('mouseEvents'))),
    ...write(proto, 'onMouseWheel', fn('', [
      ...write(self, 'wheelDelta', get('delta')),
      ...write(self, 'wheelClip', get('target')),
    ], ['delta', 'target'])),
    ...write(proto, 'hideCursor', fn('', [...call(get('Mouse'), 'hide'), 0x3e])),
    ...write(proto, 'showCursor', fn('', [...call(get('Mouse'), 'show'), 0x3e])),
    ...write(proto, 'onResize', fn('', write(self, 'resized', member(get('Stage'), 'width')))),
  ];
  const construct = [
    ...write(self, '__proto__', proto),
    ...self, ...int(1), ...doc, ...str('call'), 0x52, 0x17,
  ];
  const frame = [
    // if (this.__proto__ !== Main.prototype) { this.__proto__ = Main.prototype; Main.call(this); }
    ...member(self, '__proto__'), ...proto, 0x66, ...action(0x9d, u16(construct.length)), ...construct,
    ...call(key, 'addListener', self), 0x17,
    ...call(get('Mouse'), 'addListener', self), 0x17,
    ...call(get('Stage'), 'addListener', self), 0x17,
    ...write(self, 'listeners', member(key, '_listeners')),
    ...write(self, 'savedHide', member(get('Mouse'), 'hide')),
    ...write(self, 'result', [...int(0), ...self, ...str('label'), 0x52]),
    ...write(self, 'overridden', [...int(0), ...str('loadMovie'), 0x3d]),
    ...write(self, 'badCast', [...iface, ...int(42), 0x2b]),
    ...write(self, 'isNamed', [...self, ...iface, 0x54]),
    ...write(self, 'castNamed', [...iface, ...self, 0x2b, ...self, 0x66]),
    ...write(self, 'isMovieClip', [...self, ...get('MovieClip'), 0x54]),
    ...write(self, 'denied', member(proto, 'constructor')),
    ...write(self, '__proto__', get('_global')), // foreign objects are never prototypes
    ...write(self, 'sameProto', [...member(self, '__proto__'), ...proto, 0x66]),
    ...write(self, 'plain', [...int(0), ...str('Main'), 0x40]), // new Main()
    ...write(self, 'plainValue', member(member(self, 'plain'), 'value')),
    0x07, 0,
  ];
  const body = [
    8, 0, 0, 24, 2, 0, // empty RECT, 24 fps, 2 frames
    ...tag(39, [...u16(1), ...u16(1), ...tag(1), ...tag(0)]),
    ...tag(59, [...u16(1), ...init, 0]),
    ...tag(12, frame), ...tag(1), ...tag(1), ...tag(0),
  ];
  return Buffer.from([70, 87, 83, 8, ...u32(body.length + 8), ...body]);
}

test('AVM1 child binds its FP8 document class once and keeps virtual prototypes local to each Loader', async t => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const project = {
    format_version: 6, name: 'Host', width: 320, height: 240, fps: 24,
    background: [255, 255, 255, 255], root: 'root', resources: [],
    symbols: [{ id: 'root', name: 'Root', kind: 'movie_clip', timeline: {
      frame_count: 1, scripts: [],
      layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [
        { frame: 0, elements: [], label: '', tween: null },
      ] }],
    } }],
  };
  const player = new runtimeWasm.WebPlayer(JSON.stringify(project));
  const canvas = {
    style: {}, addEventListener() {}, removeEventListener() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 320, height: 240 }),
  };
  const { host } = createRuntimeHost(resolve(__dirname, '../..'), player, [], {
    project, bundle: { project }, functions: new Map(), canvas,
  });
  const Loader = host.program().type('flash.display.Loader');
  const ByteArray = host.program().type('flash.utils.ByteArray');
  const parent = host.proxyFor([]);
  const wrapper = parent.createEmptyMovieClip('outer', 1);
  const loaders = [];
  t.after(() => {
    for (const loader of loaders) loader.unloadAndStop();
    player.free();
  });

  async function load() {
    const loader = new Loader();
    loaders.push(loader);
    wrapper.addChild(loader);
    const bytes = new ByteArray();
    for (const b of documentSwf()) bytes.writeByte(b);
    await new Promise((ok, fail) => {
      loader.contentLoaderInfo.addEventListener('complete', ok);
      loader.contentLoaderInfo.addEventListener('ioError', e => fail(new Error(e.text)));
      loader.loadBytes(bytes);
    });
    return loader.content;
  }
  const parentListener = { count: 0, onKeyDown() { this.count++; } };
  host.legacy().Key.addListener(parentListener);
  const listenersBefore = host.legacy().Key._listeners.length;
  const child = await load();
  assert.equal(child.result, 42, 'inherited method reads the property set by the constructor');
  assert.equal(child.raw, 41);
  assert.equal(child.stageW, 320);
  assert.equal(child.stageH, 240);
  assert.equal(host.stage().stage.stageWidth, 320);
  assert.equal(child.Base.instances, 2, 'MovieClip super() terminates for both the document and new Main()');
  assert.equal(child.plainValue, 42, 'class accessors also work for new Main()');
  assert.equal(child.runs, 1);
  assert.equal(child.overridden, 'local override');
  assert.equal(child.badCast, null);
  assert.equal(child.isNamed, true);
  assert.equal(child.castNamed, true);
  assert.equal(child.isMovieClip, true);
  assert.equal(child.sameProto, true);
  assert.equal(child.denied, undefined);
  assert.equal(child.listeners, undefined, 'the host listener list stays private');
  assert.equal(child.rootRef(), parent);
  wrapper._lockroot = true;
  assert.equal(child.rootRef(), wrapper, 'a loaded movie sees its nearest locked ancestor');
  child._lockroot = true;
  assert.equal(child.rootRef(), child, '_root follows explicit lock changes even inside a previously created method');
  assert.equal(child.levelZero(), parent);
  child._lockroot = false;
  assert.equal(child.rootRef(), wrapper);
  wrapper._lockroot = false;
  assert.equal(child.rootRef(), parent);
  assert.notEqual(Object.getPrototypeOf(child), child.Main.prototype);
  child.raw = 9;
  child.gotoAndStop(2);
  child.gotoAndStop(1);
  assert.equal(child.runs, 1, 'revisiting the first frame does not recreate the document');
  assert.equal(child.result, 10);
  const stage = host.stage();
  const arrow = () => {
    const event = { key: 'ArrowRight', code: 'ArrowRight', keyCode: 39 };
    stage.handleKey('keydown', event);
    stage.handleKey('keyup', event);
  };
  assert.equal(host.legacy().Key._listeners.length, listenersBefore + 1);
  arrow();
  assert.equal(child.presses, 1, 'replaying the first frame does not duplicate registration');
  assert.equal(child.keyCode, 39);
  assert.equal(child.rightDown, true);
  assert.equal(child.rightUp, false);
  stage.handlePointer('pointerdown', { button: 0, buttons: 1, clientX: 10, clientY: 10 }, child);
  stage.handlePointer('pointerup', { button: 0, buttons: 0, clientX: 10, clientY: 10 }, child);
  assert.equal(child.mouseEvents, 2, 'onMouseDown and an explicit Mouse listener are distinct routes');
  stage.resize(400, 300);
  assert.equal(child.resized, 400);

  const sibling = await load();
  assert.equal(sibling.result, 42);
  assert.notEqual(sibling.Main, child.Main);
  assert.equal(parent.Main, undefined);
  assert.equal(parent.raw, undefined);
  assert.equal(host.legacy().Key._listeners.length, listenersBefore + 2);
  // A focused clip receives key events independently of Key.addListener.
  stage.stage.focus = null;
  assert.equal(child.detachKey(), true);
  assert.equal(child.detachKey(), false);
  arrow();
  assert.equal(child.presses, 1);
  assert.equal(sibling.presses, 1);
  const inner = child.createEmptyMovieClip('inside', 5);
  stage.handlePointer('wheel', { clientX: 10, clientY: 10, deltaY: 120 }, inner);
  assert.equal(child.wheelClip, inner);
  assert.equal(child.wheelDelta, -1);
  assert.equal(sibling.wheelClip, undefined);
  stage.handlePointer('wheel', { clientX: 10, clientY: 10, deltaY: -120 }, sibling);
  assert.equal(sibling.wheelClip, sibling);
  assert.equal(sibling.wheelDelta, 1);
  assert.equal(child.wheelClip, inner);
  assert.equal(child.hideCursor(), 1);
  assert.equal(sibling.hideCursor(), 0);
  assert.equal(child.showCursor(), 0);
  assert.equal(canvas.style.cursor, 'none', 'sibling hide request is still in effect');
  const lateHide = sibling.savedHide;
  loaders.pop().unloadAndStop();
  assert.notEqual(canvas.style.cursor, 'none');
  lateHide();
  assert.notEqual(canvas.style.cursor, 'none', 'retired code cannot hide the cursor');
  assert.equal(host.legacy().Key._listeners.length, listenersBefore, 'unload removes only that SWF’s listeners');
  arrow();
  assert.equal(child.presses, 1);
  assert.equal(parentListener.count, 3, 'child removal neither duplicates nor removes a parent listener');
  host.legacy().Key.removeListener(parentListener);
  child.hideCursor();
  assert.equal(canvas.style.cursor, 'none');
  host.resetProject();
  loaders.length = 0; // Restart already retired all loaders.
  assert.notEqual(canvas.style.cursor, 'none', 'Restart restores visibility');
});
