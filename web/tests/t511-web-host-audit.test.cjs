'use strict';

// Regression suite for T-511 Browser Host JS audit items:
// RT-01, RT-02, RT-04, RT-07, RT-08, RT-19, RT-21, RT-22, RT-26, RT-30, RT-41, RT-42, RT-43, RT-46.

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const root = path.resolve(__dirname, '../..');
const runtimeDir = path.resolve(root, 'target/web-runtime');
const webDir = path.resolve(root, 'web');

const Events = require('../events.js');
const StageMod = require('../stage.js');
const LegacyInput = require('../legacy-input.js');
const PreviewMod = require('../preview.js');
const ByteArrayMod = require('../byte-array.js');
const NetMod = require('../net.js');
const StorageMod = require('../storage.js');
const AmfMod = require('../amf.js');
const VideoMod = require('../video.js');
const DomLayoutMod = require('../dom-layout.js');
const MediaEventsMod = require('../as3-media-events.js');

const PNG_1X1_BYTES = Uint8Array.from(
  Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
    'base64'
  )
);

let sharedRustHostPromise = null;
function loadRustHostModules() {
  if (!sharedRustHostPromise) {
    sharedRustHostPromise = Promise.all([
      import('../../crates/neoflash-script/tests/rust-runtime-host.mjs'),
      import('../../crates/neoflash-script/tests/host-integration.mjs'),
    ]).then(([wasmMod, integrationMod]) => ({
      runtimeWasm: wasmMod.runtimeWasm,
      createRuntimeHost: integrationMod.createRuntimeHost,
    }));
  }
  return sharedRustHostPromise;
}

function makeFakeElement(tag = 'div', ownerDoc = null) {
  const attrs = new Map();
  const listeners = new Map();
  const children = [];
  const styleProps = new Map();
  const classSet = new Set();
  const style = new Proxy(
    {},
    {
      get(_t, prop) {
        if (prop === 'setProperty') return (k, v) => styleProps.set(k, String(v));
        if (prop === 'removeProperty') return (k) => styleProps.delete(k);
        return styleProps.get(prop) ?? '';
      },
      set(_t, prop, val) {
        styleProps.set(prop, String(val));
        return true;
      },
    }
  );
  const matchesSingleSelector = (node, rawSel) => {
    const sel = rawSel.trim();
    if (!sel) return false;
    const attrMatch = /^([a-zA-Z0-9_-]+)?\[([a-zA-Z0-9_-]+)(?:="([^"]*)")?\]$/.exec(sel);
    if (attrMatch) {
      const [, tagPart, attrName, attrVal] = attrMatch;
      if (tagPart && node.tagName.toLowerCase() !== tagPart.toLowerCase()) return false;
      if (!node.hasAttribute(attrName)) return false;
      return attrVal === undefined || node.getAttribute(attrName) === attrVal;
    }
    if (sel.startsWith('#')) return node.id === sel.slice(1);
    if (sel.startsWith('.')) return node.classList.contains(sel.slice(1));
    return node.tagName.toLowerCase() === sel.toLowerCase();
  };
  const matchesSelectorList = (node, selector) =>
    String(selector || '')
      .split(',')
      .some((part) => matchesSingleSelector(node, part));

  const el = {
    tagName: String(tag).toUpperCase(),
    id: '',
    ownerDocument: ownerDoc,
    style,
    dataset: {},
    children,
    parentNode: null,
    hidden: false,
    disabled: false,
    readOnly: false,
    tabIndex: -1,
    scrollLeft: 0,
    scrollTop: 0,
    get parentElement() { return el.parentNode; },
    textContent: '',
    innerHTML: '',
    value: '',
    type: String(tag).toLowerCase() === 'input' ? 'text' : '',
    selectionStart: 0,
    selectionEnd: 0,
    selectionDirection: 'forward',
    clientWidth: 640,
    clientHeight: 480,
    width: 640,
    height: 480,
    _listeners: listeners,
    listenerCount(type) {
      let total = 0;
      for (const [k, list] of listeners.entries()) {
        if (!type || k === type) total += list.length;
      }
      return total;
    },
    classList: {
      add(...names) { for (const n of names) if (n) classSet.add(n); },
      remove(...names) { for (const n of names) classSet.delete(n); },
      toggle(n, force) {
        const shouldHave = force !== undefined ? Boolean(force) : !classSet.has(n);
        if (shouldHave) classSet.add(n); else classSet.delete(n);
        return shouldHave;
      },
      contains(n) { return classSet.has(n); },
    },
    get className() { return [...classSet].join(' '); },
    set className(val) {
      classSet.clear();
      for (const part of String(val || '').split(/\s+/).filter(Boolean)) classSet.add(part);
    },
    setAttribute(k, v) {
      const key = String(k);
      const str = String(v);
      attrs.set(key, str);
      if (key === 'id') el.id = str;
      if (key === 'class') el.className = str;
      if (key.startsWith('data-')) {
        const camel = key.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        el.dataset[camel] = str;
      }
    },
    getAttribute(k) { return attrs.has(String(k)) ? attrs.get(String(k)) : null; },
    removeAttribute(k) { attrs.delete(String(k)); },
    hasAttribute(k) { return attrs.has(String(k)); },
    get firstElementChild() { return children[0] || null; },
    get nextElementSibling() {
      if (!el.parentNode) return null;
      const sibs = el.parentNode.children;
      const idx = sibs.indexOf(el);
      return idx >= 0 && idx + 1 < sibs.length ? sibs[idx + 1] : null;
    },
    getBoundingClientRect() {
      return {
        left: 0,
        top: 0,
        width: el.width || el.clientWidth || 640,
        height: el.height || el.clientHeight || 480,
        right: el.width || el.clientWidth || 640,
        bottom: el.height || el.clientHeight || 480,
      };
    },
    contains(other) {
      for (let cur = other; cur; cur = cur.parentNode) {
        if (cur === el) return true;
      }
      return false;
    },
    querySelector(selector) {
      for (const child of children) {
        if (matchesSelectorList(child, selector)) return child;
        const found = child.querySelector?.(selector);
        if (found) return found;
      }
      return null;
    },
    querySelectorAll(selector) {
      const out = [];
      const walk = (node) => {
        for (const child of node.children || []) {
          if (matchesSelectorList(child, selector)) out.push(child);
          walk(child);
        }
      };
      walk(el);
      return out;
    },
    insertBefore(child, refNode) {
      if (child.parentNode) child.parentNode.removeChild(child);
      child.parentNode = el;
      const idx = refNode ? children.indexOf(refNode) : -1;
      if (idx >= 0) children.splice(idx, 0, child);
      else children.push(child);
      return child;
    },
    appendChild(child) {
      if (child.parentNode) child.parentNode.removeChild(child);
      child.parentNode = el;
      children.push(child);
      return child;
    },
    removeChild(child) {
      const idx = children.indexOf(child);
      if (idx >= 0) {
        children.splice(idx, 1);
        child.parentNode = null;
      }
      return child;
    },
    remove() { if (el.parentNode) el.parentNode.removeChild(el); },
    replaceChildren(...next) {
      for (const c of children) c.parentNode = null;
      children.length = 0;
      for (const c of next) el.appendChild(c);
    },
    setSelectionRange(s, e, dir = 'forward') {
      el.selectionStart = s;
      el.selectionEnd = e;
      el.selectionDirection = dir;
    },
    setPointerCapture() {},
    releasePointerCapture() {},
    addEventListener(type, fn, opts) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push({ fn, capture: typeof opts === 'boolean' ? opts : Boolean(opts?.capture) });
    },
    removeEventListener(type, fn, opts) {
      const arr = listeners.get(type);
      if (!arr) return;
      const cap = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
      const idx = arr.findIndex((entry) => entry.fn === fn && entry.capture === cap);
      if (idx >= 0) arr.splice(idx, 1);
    },
    dispatchEvent(evt) {
      if (!evt.target) evt.target = el;
      if (evt.defaultPrevented === undefined) evt.defaultPrevented = false;
      if (!evt.preventDefault) evt.preventDefault = function () { this.defaultPrevented = true; };
      if (!evt.stopPropagation) evt.stopPropagation = function () { this.cancelBubble = true; };
      const pathNodes = [];
      for (let cur = el; cur; cur = cur.parentNode) pathNodes.push(cur);
      for (let i = pathNodes.length - 1; i > 0; i--) {
        const node = pathNodes[i];
        for (const entry of [...(node._listeners?.get(evt.type) || [])]) {
          if (entry.capture) entry.fn.call(node, evt);
        }
        if (evt.cancelBubble) return !evt.defaultPrevented;
      }
      for (let i = 0; i < pathNodes.length; i++) {
        const node = pathNodes[i];
        for (const entry of [...(node._listeners?.get(evt.type) || [])]) {
          if (i === 0 || !entry.capture) entry.fn.call(node, evt);
        }
        if (evt.cancelBubble || evt.bubbles === false) break;
      }
      return !evt.defaultPrevented;
    },
    click() {
      if (el.disabled) return;
      el.dispatchEvent({ type: 'click', bubbles: true, cancelable: true, button: 0, detail: 1, clientX: 10, clientY: 10 });
    },
    focus() { if (ownerDoc) ownerDoc.activeElement = el; },
    blur() { if (ownerDoc && ownerDoc.activeElement === el) ownerDoc.activeElement = null; },
    getContext() {
      return {
        font: '12px sans-serif',
        fillStyle: '#000',
        strokeStyle: '#000',
        globalAlpha: 1,
        globalCompositeOperation: 'source-over',
        lineWidth: 1,
        lineCap: 'round',
        lineJoin: 'round',
        miterLimit: 3,
        imageSmoothingEnabled: true,
        save() {},
        restore() {},
        setTransform() {},
        transform() {},
        scale() {},
        translate() {},
        rotate() {},
        beginPath() {},
        closePath() {},
        moveTo() {},
        lineTo() {},
        quadraticCurveTo() {},
        bezierCurveTo() {},
        rect() {},
        arc() {},
        ellipse() {},
        fill() {},
        stroke() {},
        clip() {},
        clearRect() {},
        fillRect() {},
        strokeRect() {},
        drawImage() {},
        fillText() {},
        measureText(t) { return { width: String(t || '').length * 8 }; },
        isPointInPath: () => false,
        isPointInStroke: () => false,
        createLinearGradient: () => ({ addColorStop() {} }),
        createRadialGradient: () => ({ addColorStop() {} }),
        createPattern: () => ({}),
        getImageData: (_x, _y, w, h) => ({ data: new Uint8ClampedArray(Math.max(1, w) * Math.max(1, h) * 4), width: w, height: h }),
        putImageData() {},
      };
    },
  };
  return el;
}

function createFakeDocument() {
  const docListeners = new Map();
  const fakeDoc = {
    documentElement: null,
    head: null,
    body: null,
    currentScript: null,
    activeElement: null,
    hidden: false,
    visibilityState: 'visible',
    fullscreenEnabled: true,
    fullscreenElement: null,
    baseURI: 'http://127.0.0.1/index.html',
    defaultView: null,
    createElement: (tag) => makeFakeElement(tag, fakeDoc),
    createElementNS: (_ns, tag) => makeFakeElement(tag, fakeDoc),
    getElementById(id) {
      return fakeDoc.documentElement?.querySelector(`#${id}`) || null;
    },
    querySelector(sel) {
      return fakeDoc.documentElement?.querySelector(sel) || null;
    },
    querySelectorAll(sel) {
      return fakeDoc.documentElement?.querySelectorAll(sel) || [];
    },
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, capture: typeof opts === 'boolean' ? opts : Boolean(opts?.capture) });
    },
    removeEventListener(type, fn, opts) {
      const arr = docListeners.get(type);
      if (!arr) return;
      const cap = typeof opts === 'boolean' ? opts : Boolean(opts?.capture);
      const idx = arr.findIndex((e) => e.fn === fn && e.capture === cap);
      if (idx >= 0) arr.splice(idx, 1);
    },
    dispatchEvent(evt) {
      for (const e of [...(docListeners.get(evt.type) || [])]) e.fn.call(fakeDoc, evt);
      return !evt.defaultPrevented;
    },
  };
  fakeDoc.documentElement = makeFakeElement('html', fakeDoc);
  fakeDoc.head = makeFakeElement('head', fakeDoc);
  fakeDoc.body = makeFakeElement('body', fakeDoc);
  fakeDoc.documentElement.appendChild(fakeDoc.head);
  fakeDoc.documentElement.appendChild(fakeDoc.body);
  return fakeDoc;
}

function makeSimpleProject({
  name = 'TestProj',
  frameCount = 2,
  scripts = [],
  resources = [],
  elements = [],
  language = 'action_script3',
} = {}) {
  return {
    format_version: 6,
    name,
    width: 320,
    height: 240,
    fps: 24,
    background: [20, 24, 34, 255],
    root: 'root',
    resources,
    symbols: [
      {
        id: 'root',
        name: 'Scene 1',
        kind: 'movie_clip',
        timeline: {
          frame_count: frameCount,
          layers: [
            {
              id: 'layer_0',
              name: 'Layer 1',
              visible: true,
              locked: false,
              keyframes: Array.from({ length: frameCount }, (_, idx) => ({
                frame: idx,
                label: idx === 0 ? 'start' : `f${idx + 1}`,
                tween: null,
                elements: idx === 0 ? elements : [],
              })),
            },
          ],
          scripts: scripts.map(({ frame, source, lang }) => ({
            frame,
            script: { language: lang || language, source },
          })),
        },
      },
    ],
  };
}

// ---------------------------------------------------------------------------
// 1. RT-01 + RT-02: Mount-scoped script handlers, childProgram, & relative assets
// ---------------------------------------------------------------------------
test('RT-01 & RT-02: child published mounts scope identical script handlers, pass childProgram, isolate relative resources/aliases, and unload cleanly', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();

  const sharedSource = 'stop();';
  const rootProject = makeSimpleProject({
    name: 'ParentRoot',
    frameCount: 2,
    scripts: [
      { frame: 0, source: sharedSource },
      { frame: 1, source: sharedSource },
    ],
    resources: [
      { id: 'r_root_cfg', path: 'assets/config.txt', media_type: 'text/plain', data_base64: Buffer.from('ROOT_CONFIG').toString('base64') },
      { id: 'r_shared_only', path: 'shared/common.txt', media_type: 'text/plain', data_base64: Buffer.from('ROOT_SHARED_FALLBACK').toString('base64') },
    ],
  });

  const child1Project = makeSimpleProject({
    name: 'ChildOne',
    frameCount: 2,
    scripts: [
      { frame: 0, source: sharedSource },
      { frame: 1, source: sharedSource },
    ],
    resources: [
      // Distinct id vs path exercises `pathMap[res.path]` instead of `pathMap[res.id]`!
      { id: 'uuid-child-1-cfg', path: 'assets/config.txt', media_type: 'text/plain', data_base64: Buffer.from('CHILD_ONE_CONFIG').toString('base64') },
      { id: 'uuid-child-1-private', path: 'private/secret1.txt', media_type: 'text/plain', data_base64: Buffer.from('CHILD_ONE_SECRET').toString('base64') },
    ],
  });

  const child2Project = makeSimpleProject({
    name: 'ChildTwo',
    frameCount: 2,
    scripts: [
      { frame: 0, source: sharedSource },
      { frame: 1, source: sharedSource },
    ],
    resources: [
      { id: 'uuid-child-2-cfg', path: 'assets/config.txt', media_type: 'text/plain', data_base64: Buffer.from('CHILD_TWO_CONFIG').toString('base64') },
    ],
  });

  const fetchCalls = new Map();
  const childBundlesByUrl = new Map();

  const buildBundlePayload = (proj, programTag, handlerLabel, aliases) => ({
    neoflash_format: 'published-bundle-v1',
    project: proj,
    resource_aliases: aliases,
    program: {
      source_url: `${programTag}-program.js`,
      code: `return {
        tag: ${JSON.stringify(programTag)},
        builtins: __nfBuiltins,
        type(name) { return __nfBuiltins[name]; },
        is(val, name) { return Boolean(__nfBuiltins[name]?.__nfIs?.(val)); },
      };`,
    },
    scripts: [
      {
        language: 'action_script3',
        source: sharedSource,
        location: `${handlerLabel}:frame`,
        code: `
          const URLLoader = __nfProgram.type('flash.net.URLLoader');
          const URLRequest = __nfProgram.type('flash.net.URLRequest');
          let directData = null, aliasData = null, sharedData = null;
          const maybeDone = () => {
            if (directData !== null && aliasData !== null && sharedData !== null) {
              trace(${JSON.stringify(handlerLabel)} + '|' + __nfProgram.tag + '|' + directData + '|' + aliasData + '|' + sharedData);
            }
          };
          const directLoader = new URLLoader();
          directLoader.addEventListener('complete', () => { directData = String(directLoader.data); maybeDone(); });
          directLoader.load(new URLRequest('./assets/config.txt'));
          const aliasLoader = new URLLoader();
          aliasLoader.addEventListener('complete', () => { aliasData = String(aliasLoader.data); maybeDone(); });
          aliasLoader.load(new URLRequest('config.txt'));
          const sharedLoader = new URLLoader();
          sharedLoader.addEventListener('complete', () => { sharedData = String(sharedLoader.data); maybeDone(); });
          sharedLoader.load(new URLRequest('shared/common.txt'));
        `,
      },
    ],
  });

  childBundlesByUrl.set(
    'http://example.test/child1/bundle.json',
    buildBundlePayload(child1Project, 'PROG_CHILD_1', 'H_CHILD_1', { 'config.txt': 'assets/config.txt' })
  );
  childBundlesByUrl.set(
    'http://example.test/child2/bundle.json',
    buildBundlePayload(child2Project, 'PROG_CHILD_2', 'H_CHILD_2', { 'config.txt': 'assets/config.txt' })
  );

  const rootBundle = {
    project: rootProject,
    program: {
      source_url: 'root-program.js',
      code: `return {
        tag: "PROG_ROOT",
        builtins: __nfBuiltins,
        type(name) { return __nfBuiltins[name]; },
        is(val, name) { return Boolean(__nfBuiltins[name]?.__nfIs?.(val)); },
      };`,
    },
  };

  const rootCompiledScripts = [
    {
      script: { language: 'action_script3', source: sharedSource },
      location: 'H_ROOT:frame',
      code: `
        const URLLoader = __nfProgram.type('flash.net.URLLoader');
        const URLRequest = __nfProgram.type('flash.net.URLRequest');
        let directData = null, aliasData = null;
        const maybeDone = () => {
          if (directData !== null && aliasData !== null) {
            trace('H_ROOT|' + __nfProgram.tag + '|' + directData + '|' + aliasData);
          }
        };
        const directLoader = new URLLoader();
        directLoader.addEventListener('complete', () => { directData = String(directLoader.data); maybeDone(); });
        directLoader.load(new URLRequest('assets/config.txt'));
        const aliasLoader = new URLLoader();
        aliasLoader.addEventListener('complete', () => { aliasData = String(aliasLoader.data); maybeDone(); });
        aliasLoader.load(new URLRequest('config.txt'));
      `,
    },
  ];

  const player = new runtimeWasm.WebPlayer(JSON.stringify(rootProject));
  const functionsMap = new Map();
  const { host, traceCalls } = createRuntimeHost(root, player, rootCompiledScripts, {
    project: rootProject,
    bundle: rootBundle,
    functions: functionsMap,
    net: {
      resourceAliases: { 'config.txt': 'assets/config.txt' },
      fetch: async (url) => {
        fetchCalls.set(url, (fetchCalls.get(url) || 0) + 1);
        const found = childBundlesByUrl.get(url);
        if (!found) return { ok: false, status: 404, text: async () => 'Not found', arrayBuffer: async () => new ArrayBuffer(0) };
        const txt = JSON.stringify(found);
        return { ok: true, status: 200, text: async () => txt, arrayBuffer: async () => Buffer.from(txt, 'utf8') };
      },
    },
  });

  try {
    host.dispatchScripts();
    await new Promise((r) => setTimeout(r, 15));
    assert.deepEqual(traceCalls, [['H_ROOT|PROG_ROOT|ROOT_CONFIG|ROOT_CONFIG']]);

    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const URLRequest = prog.type('flash.net.URLRequest');
    const URLLoader = prog.type('flash.net.URLLoader');
    const rootClip = host.proxyFor([]);

    const loader1 = new Loader();
    const loader2 = new Loader();
    rootClip.addChild(loader1);
    rootClip.addChild(loader2);

    traceCalls.length = 0;
    loader1.load(new URLRequest('http://example.test/child1/bundle.json'));
    loader2.load(new URLRequest('http://example.test/child2/bundle.json'));
    await new Promise((r) => setTimeout(r, 40));

    // Both children executed their OWN `"stop();"` handler with their OWN `childProgram` and relative resources/aliases!
    const mountTraces = traceCalls.map((args) => args.join(' '));
    assert.ok(
      mountTraces.includes('H_CHILD_1|PROG_CHILD_1|CHILD_ONE_CONFIG|CHILD_ONE_CONFIG|ROOT_SHARED_FALLBACK'),
      `Child 1 must run its own handler + childProgram + prefixed resources/aliases, got: ${JSON.stringify(mountTraces)}`
    );
    assert.ok(
      mountTraces.includes('H_CHILD_2|PROG_CHILD_2|CHILD_TWO_CONFIG|CHILD_TWO_CONFIG|ROOT_SHARED_FALLBACK'),
      `Child 2 must run its own handler + childProgram + prefixed resources/aliases, got: ${JSON.stringify(mountTraces)}`
    );

    // Root's `"stop();"` handler was NEVER overwritten by Child 1 or Child 2!
    traceCalls.length = 0;
    rootClip.gotoAndStop(2);
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(traceCalls, [['H_ROOT|PROG_ROOT|ROOT_CONFIG|ROOT_CONFIG']]);

    // Root requesting Child 1's private relative asset must NOT resolve Child 1's private bundle resource
    const probePrivate = new URLLoader();
    let privateIoError = false;
    probePrivate.addEventListener('ioError', () => { privateIoError = true; });
    probePrivate.load(new URLRequest('private/secret1.txt'));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(privateIoError, true, 'Root URLLoader must not resolve child-private relative resource');

    // Unloading Child 1 deletes ONLY Child 1's handlers and resources; Root and Child 2 remain intact!
    loader1.unload();
    traceCalls.length = 0;
    rootClip.gotoAndStop(1);
    loader2.content.gotoAndStop(2);
    await new Promise((r) => setTimeout(r, 20));
    const postUnloadTraces = traceCalls.map((args) => args.join(' '));
    assert.ok(postUnloadTraces.includes('H_ROOT|PROG_ROOT|ROOT_CONFIG|ROOT_CONFIG'), 'Root handler still intact after Child 1 unload');
    assert.ok(
      postUnloadTraces.includes('H_CHILD_2|PROG_CHILD_2|CHILD_TWO_CONFIG|CHILD_TWO_CONFIG|ROOT_SHARED_FALLBACK'),
      'Sibling Child 2 handler and resources still intact after Child 1 unload'
    );
  } finally {
    host.disposeFamily();
    player.free();
  }
});

// ---------------------------------------------------------------------------
// 2. RT-04 + RT-08: Concurrent mountInstance ownership race & pre-supplied DOM cleanup
// ---------------------------------------------------------------------------
function createBrowserMountVm({ customFetch } = {}) {
  const fakeDoc = createFakeDocument();
  const winListeners = new Map();
  const wasmBytesB64 = fs.readFileSync(path.join(runtimeDir, 'neoflash_web_bg.wasm')).toString('base64');

  class FakeCustomEvent {
    constructor(type, init = {}) {
      this.type = type;
      this.cancelable = Boolean(init.cancelable);
      this.detail = init.detail ?? null;
      this.defaultPrevented = false;
    }
    preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
  }

  const ctx = vm.createContext({
    TextEncoder,
    TextDecoder,
    WebAssembly,
    URL,
    Request,
    Response,
    Uint8Array,
    Uint8ClampedArray,
    Uint16Array,
    Int32Array,
    Float32Array,
    Float64Array,
    ArrayBuffer,
    DataView,
    Promise,
    Map,
    Set,
    WeakMap,
    WeakSet,
    Symbol,
    Proxy,
    Reflect,
    Math,
    Date,
    JSON,
    Error,
    TypeError,
    RangeError,
    ReferenceError,
    SyntaxError,
    CustomEvent: FakeCustomEvent,
    Event: FakeCustomEvent,
    btoa: (s) => Buffer.from(s, 'binary').toString('base64'),
    atob: (s) => Buffer.from(s, 'base64').toString('binary'),
    queueMicrotask,
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
    requestAnimationFrame: () => 1,
    cancelAnimationFrame() {},
    performance: { now: () => 0 },
    navigator: {},
    location: { href: 'http://127.0.0.1/index.html', protocol: 'http:', hostname: '127.0.0.1' },
    screen: { width: 1920, height: 1080 },
    devicePixelRatio: 1,
    document: fakeDoc,
    fetch: customFetch,
    __NEOFLASH_MANUAL_MOUNT__: true,
    addEventListener(type, fn, opts) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push({ fn, opts });
    },
    removeEventListener(type, fn) {
      const list = winListeners.get(type) || [];
      const idx = list.findIndex((e) => e.fn === fn);
      if (idx >= 0) list.splice(idx, 1);
    },
    dispatchEvent(evt) {
      for (const e of [...(winListeners.get(evt.type) || [])]) e.fn(evt);
      return !evt.defaultPrevented;
    },
    console: { log() {}, info() {}, warn() {}, error() {} },
  });
  ctx.window = ctx;
  ctx.globalThis = ctx;
  ctx.self = ctx;
  fakeDoc.defaultView = ctx;

  // Register baseline standalone error/loading elements required by runtime.js top-level lookup
  const errEl = fakeDoc.createElement('div');
  errEl.id = 'error';
  fakeDoc.body.appendChild(errEl);
  const loadEl = fakeDoc.createElement('div');
  loadEl.id = 'loading';
  fakeDoc.body.appendChild(loadEl);

  vm.runInContext(fs.readFileSync(path.join(runtimeDir, 'neoflash_web.js'), 'utf8'), ctx);
  for (const file of [
    'as-intrinsics.js',
    'preview.js',
    'path.js',
    'accessibility.js',
    'events.js',
    'geom.js',
    'geom3d.js',
    'display.js',
    'stage.js',
    'legacy-input.js',
    'timers.js',
    'byte-array.js',
    'net.js',
    'loader.js',
    'runtime.js',
  ]) {
    const fullPath = fs.existsSync(path.join(webDir, file))
      ? path.join(webDir, file)
      : path.join(runtimeDir, file);
    if (fs.existsSync(fullPath)) {
      vm.runInContext(fs.readFileSync(fullPath, 'utf8'), ctx);
    }
  }

  return { ctx, fakeDoc, wasmBytesB64 };
}

test('RT-04: concurrent NeoFlashRuntime.mount(container, ...) cancels superseded in-flight mount before first await and keeps second mount live', async () => {
  let resolveFirstFetch = null;
  const firstFetchGate = new Promise((resolve) => { resolveFirstFetch = resolve; });

  const { ctx, fakeDoc, wasmBytesB64 } = createBrowserMountVm({
    customFetch: async (url) => {
      const strUrl = String(url);
      if (strUrl.includes('first/bundle.js')) {
        await firstFetchGate;
        const b1 = {
          project: makeSimpleProject({ name: 'FirstSuperseded', frameCount: 2 }),
          scripts: [],
          wasm: wasmBytesB64,
        };
        return { ok: true, status: 200, text: async () => `window.NeoFlashBundle = ${JSON.stringify(b1)};` };
      }
      const b2 = {
        project: makeSimpleProject({ name: 'SecondWinner', frameCount: 5 }),
        scripts: [],
        wasm: wasmBytesB64,
      };
      return { ok: true, status: 200, text: async () => `window.NeoFlashBundle = ${JSON.stringify(b2)};` };
    },
  });

  const container = fakeDoc.createElement('div');
  fakeDoc.body.appendChild(container);

  // Kick off mount #1 (blocks inside fetchModuleBundle at first await), then immediately kick off mount #2!
  const mount1Promise = ctx.NeoFlashRuntime.mount(container, {
    baseUrl: 'http://127.0.0.1/first/',
    bundleUrl: 'http://127.0.0.1/first/bundle.js',
  });
  const mount2Promise = ctx.NeoFlashRuntime.mount(container, {
    baseUrl: 'http://127.0.0.1/second/',
    bundleUrl: 'http://127.0.0.1/second/bundle.js',
  });

  const handle2 = await mount2Promise;
  assert.equal(handle2.disposed, false, 'Winning second mount must be live');
  assert.equal(handle2.totalFrames, 5, 'Winning second mount owns its 5-frame project');
  assert.equal(container.children.length, 1, 'Container has exactly one mounted module root');

  // Now let the superseded mount #1 finish fetching AFTER mount #2 is already live!
  resolveFirstFetch();
  const handle1 = await mount1Promise;

  assert.equal(handle1.disposed, true, 'Superseded first mount must resolve as a disposed handle');
  assert.equal(handle2.disposed, false, 'Late-resolving first mount must NEVER tear down winning second mount');
  assert.equal(container.children.length, 1, 'Superseded mount must not append duplicate DOM into container');

  handle2.destroy();
  assert.equal(handle2.disposed, true);
  assert.equal(container.children.length, 0, 'Destroying winning mount removes its owned DOM root');
});

test('RT-08: Preview.dispose() and NeoFlashRuntime.mount.destroy() remove all listeners from pre-supplied player markup without stacking on remount', async () => {
  // Direct unit check on Preview.prototype.dispose()
  {
    const vp = makeFakeElement('div');
    const space = makeFakeElement('div');
    const surf = makeFakeElement('div');
    const cnv = makeFakeElement('canvas');
    const preview = new PreviewMod.Preview(vp, space, surf, cnv, { width: 400, height: 300 }, () => {});
    assert.equal(vp.listenerCount(), 5, 'Preview attaches 5 pointer listeners on viewport');
    preview.setPan(true);
    preview.dispose();
    assert.equal(vp.listenerCount(), 0, 'Preview.dispose() removes all 5 viewport pointer listeners');
    assert.equal(preview.panMode, false);
  }

  // Full NeoFlashRuntime.mount + destroy + remount check on pre-supplied markup
  const { ctx, fakeDoc, wasmBytesB64 } = createBrowserMountVm();
  const container = fakeDoc.createElement('div');
  fakeDoc.body.appendChild(container);

  const viewport = fakeDoc.createElement('div');
  viewport.setAttribute('data-neoflash-role', 'viewport');
  const stageSpace = fakeDoc.createElement('div');
  stageSpace.setAttribute('data-neoflash-role', 'stage-space');
  const stageSurface = fakeDoc.createElement('div');
  stageSurface.setAttribute('data-neoflash-role', 'stage-surface');
  const canvas = fakeDoc.createElement('canvas');
  canvas.setAttribute('data-neoflash-role', 'stage');
  stageSurface.appendChild(canvas);
  stageSpace.appendChild(stageSurface);
  viewport.appendChild(stageSpace);
  container.appendChild(viewport);

  const controls = {};
  for (const [role, tag] of [
    ['toggle', 'button'],
    ['restart', 'button'],
    ['audio-toggle', 'button'],
    ['audio-status', 'span'],
    ['zoom', 'select'],
    ['pan', 'button'],
    ['fullscreen-toggle', 'button'],
    ['report-toggle', 'button'],
    ['size-report', 'pre'],
  ]) {
    const el = fakeDoc.createElement(tag);
    el.setAttribute('data-neoflash-role', role);
    controls[role] = el;
    container.appendChild(el);
  }

  const bundleSpec = {
    project: makeSimpleProject({ name: 'PreSuppliedMarkup', frameCount: 3 }),
    scripts: [],
    size_report: 'Total bundle: 1.2 KB',
    wasm: wasmBytesB64,
    player_config: {
      allow_fullscreen: true,
      chrome: { clean: false, show_controls: true, show_load_summary: true },
    },
  };

  const h1 = await ctx.NeoFlashRuntime.mount(container, { bundle: bundleSpec, clean: false });
  assert.equal(h1.disposed, false);
  assert.ok(controls['toggle'].listenerCount('click') > 0, 'Mounted instance binds toggle click');
  assert.ok(controls['report-toggle'].listenerCount('click') > 0, 'Mounted instance binds reportToggle click');

  h1.destroy();
  for (const role of ['toggle', 'restart', 'audio-toggle', 'zoom', 'pan', 'fullscreen-toggle', 'report-toggle']) {
    assert.equal(
      controls[role].listenerCount(),
      0,
      `After destroy(), pre-supplied control [${role}] must have 0 listeners`
    );
  }
  assert.equal(canvas.listenerCount(), 0, 'After destroy(), pre-supplied canvas must have 0 listeners');
  assert.equal(viewport.listenerCount(), 0, 'After destroy(), pre-supplied viewport must have 0 listeners');

  // Remount into the exact same pre-supplied markup and verify controls fire ONCE (not twice, which would double-toggle!)
  const h2 = await ctx.NeoFlashRuntime.mount(container, { bundle: bundleSpec, clean: false });
  assert.equal(controls['size-report'].style.display, '');
  controls['report-toggle'].click();
  assert.equal(controls['size-report'].style.display, 'block', 'Remounted reportToggle opens on single click (no double-toggle)');
  assert.equal(controls['pan'].getAttribute('aria-pressed'), null);
  controls['pan'].click();
  assert.equal(controls['pan'].getAttribute('aria-pressed'), 'true', 'Remounted pan button toggles once on single click');
  h2.destroy();
});

// ---------------------------------------------------------------------------
// 3. RT-07: AS2 LegacyInput scoped focusout, blur, and visibilitychange
// ---------------------------------------------------------------------------
test('RT-07: AS2 Key clears pressed keys on scoped focusout outside player, window blur, and hidden visibilitychange without clearing sibling player keys', () => {
  const doc = createFakeDocument();
  const winListeners = new Map();
  const fakeWin = {
    addEventListener(t, fn) {
      if (!winListeners.has(t)) winListeners.set(t, []);
      winListeners.get(t).push(fn);
    },
    removeEventListener(t, fn) {
      const list = winListeners.get(t) || [];
      const i = list.indexOf(fn);
      if (i >= 0) list.splice(i, 1);
    },
    dispatch(t) {
      for (const fn of [...(winListeners.get(t) || [])]) fn({ type: t });
    },
  };
  doc.defaultView = fakeWin;

  const makeScopedPlayer = (name) => {
    const rootEl = doc.createElement('div');
    rootEl.id = name;
    const canvasEl = doc.createElement('canvas');
    const innerBtn = doc.createElement('button');
    rootEl.appendChild(canvasEl);
    rootEl.appendChild(innerBtn);
    doc.body.appendChild(rootEl);

    const hub = Events.create({ alive: () => true });
    const stageCtrl = StageMod.create({ events: hub, width: 320, height: 240, alive: () => true });
    const legacy = LegacyInput.create({
      stage: stageCtrl.stage,
      keyTarget: rootEl,
      document: doc,
      window: fakeWin,
      onVisibility() {},
    });
    return { rootEl, canvasEl, innerBtn, hub, stageCtrl, legacy };
  };

  const playerA = makeScopedPlayer('player-a');
  const playerB = makeScopedPlayer('player-b');

  // Press Space (32) in A and Left (37) in B (KeyboardEvent(type, bubbles, cancelable, charCode, keyCode))
  playerA.hub.dispatch(playerA.stageCtrl.stage, new Events.KeyboardEvent('keyDown', true, false, 32, 32));
  playerB.hub.dispatch(playerB.stageCtrl.stage, new Events.KeyboardEvent('keyDown', true, false, 0, 37));
  assert.equal(playerA.legacy.Key.isDown(32), true);
  assert.equal(playerB.legacy.Key.isDown(37), true);

  // Focus moves INSIDE playerA (canvasA -> innerBtn): must NOT clear playerA's pressed keys!
  playerA.canvasEl.dispatchEvent({ type: 'focusout', bubbles: true, relatedTarget: playerA.innerBtn });
  assert.equal(playerA.legacy.Key.isDown(32), true, 'Internal focus move within playerA keeps key pressed');

  // Focus moves from playerA to playerB: clears ONLY playerA, leaving playerB untouched!
  playerA.canvasEl.dispatchEvent({ type: 'focusout', bubbles: true, relatedTarget: playerB.canvasEl });
  assert.equal(playerA.legacy.Key.isDown(32), false, 'Exiting playerA focus clears playerA pressed keys');
  assert.equal(playerB.legacy.Key.isDown(37), true, 'Sibling playerB pressed keys remain untouched');

  // Focus exits playerB to null (nowhere)
  playerB.canvasEl.dispatchEvent({ type: 'focusout', bubbles: true, relatedTarget: null });
  assert.equal(playerB.legacy.Key.isDown(37), false, 'focusout with null relatedTarget clears playerB keys');

  // Window blur clears pressed keys
  playerA.hub.dispatch(playerA.stageCtrl.stage, new Events.KeyboardEvent('keyDown', true, false, 97, 65));
  assert.equal(playerA.legacy.Key.isDown(65), true);
  fakeWin.dispatch('blur');
  assert.equal(playerA.legacy.Key.isDown(65), false, 'Window blur clears pressed keys');

  // Document visibilitychange (hidden) clears pressed keys
  playerA.hub.dispatch(playerA.stageCtrl.stage, new Events.KeyboardEvent('keyDown', true, false, 98, 66));
  assert.equal(playerA.legacy.Key.isDown(66), true);
  doc.hidden = true;
  doc.visibilityState = 'hidden';
  doc.dispatchEvent({ type: 'visibilitychange' });
  assert.equal(playerA.legacy.Key.isDown(66), false, 'Hidden visibilitychange clears pressed keys');

  playerA.legacy.dispose();
  playerB.legacy.dispose();
  playerA.stageCtrl.dispose();
  playerB.stageCtrl.dispose();
});

// ---------------------------------------------------------------------------
// 4. RT-19: O(N) depth-1 authored_path indexing in prepareStageAccessibility
// ---------------------------------------------------------------------------
test('RT-19: prepareStageAccessibility pre-indexes depth-1 authored_path in O(N) while preserving duplicate ambiguity exclusion', async () => {
  const N = 300;
  const elements = [];
  const extEntries = [];
  for (let i = 0; i < N; i++) {
    elements.push({
      id: `el_${i}`,
      name: `item_${i}`,
      transform: { x: (i % 20) * 10, y: Math.floor(i / 20) * 10, scale_x: 1, scale_y: 1, rotation: 0, alpha: 1 },
      kind: {
        type: 'instance',
        symbol_id: 'btn_sym',
        playback: 'independent',
      },
      scripts: [],
    });
    extEntries.push({ element_id: `el_${i}`, role: 'button', shortcut: 'Alt+B' });
  }

  const proj = makeSimpleProject({ name: 'A11yLinearPerf', frameCount: 1, elements });
  proj.format_version = 9;
  proj.symbols[0].timeline.layers[0].keyframes[0].extended_accessibility = extEntries;
  proj.symbols.push({
    id: 'btn_sym',
    name: 'BtnSym',
    kind: 'movie_clip',
    timeline: {
      frame_count: 1,
      layers: [
        {
          id: 'bl_0',
          name: 'Art',
          visible: true,
          locked: false,
          keyframes: [
            {
              frame: 0,
              label: '',
              tween: null,
              elements: [
                {
                  id: 'rect_0',
                  name: '',
                  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, alpha: 1 },
                  kind: { type: 'rectangle', width: 8, height: 8, fill: [100, 150, 200, 255], stroke: [0, 0, 0, 0], stroke_width: 0 },
                  scripts: [],
                },
              ],
            },
          ],
        },
      ],
      scripts: [],
    },
  });
  const { ctx, fakeDoc, wasmBytesB64 } = createBrowserMountVm();

  let authoredPathReads = 0;
  let graphDimensionReads = 0;
  let fallbackScans = 0;
  const sceneBoundsByPath = ctx.NeoFlashAccessibility.sceneBoundsByPath;
  ctx.NeoFlashAccessibility.sceneBoundsByPath = (...args) => {
    fallbackScans++;
    return sceneBoundsByPath(...args);
  };
  let countReads = false;
  const origDisplayCreate = ctx.NeoFlashDisplay.create.bind(ctx.NeoFlashDisplay);
  ctx.NeoFlashDisplay = {
    ...ctx.NeoFlashDisplay,
    create(opts) {
      const disp = origDisplayCreate(opts);
      const instrumentList = (list) =>
        list.map((obj) => {
          const copy = { ...obj };
          // Make el_1 also report authored_path ['el_0'] so two live objects claim 'el_0' (ambiguous!)
          const ap = Array.isArray(obj.authored_path) && obj.authored_path.length === 1 && obj.authored_path[0] === 'el_1'
            ? ['el_0']
            : obj.authored_path;
          Object.defineProperty(copy, 'authored_path', {
            enumerable: true,
            get() {
              if (countReads) authoredPathReads++;
              return ap;
            },
          });
          return copy;
        });
      return {
        ...disp,
        get(target, name) {
          if (countReads && (name === 'width' || name === 'height')) graphDimensionReads++;
          return disp.get(target, name);
        },
        nodes: () => instrumentList(disp.nodes()),
        snapshot: () => {
          const snap = disp.snapshot();
          return { ...snap, objects: instrumentList(snap.objects) };
        },
      };
    },
  };

  const container = fakeDoc.createElement('div');
  fakeDoc.body.appendChild(container);
  countReads = true;
  const handle = await ctx.NeoFlashRuntime.mount(container, {
    bundle: { project: proj, scripts: [], wasm: wasmBytesB64 },
    clean: true,
  });
  countReads = false;

  // Under O(N^2), 300 elements * 301 objects = 90,300+ reads per render!
  // Under O(N) pre-indexing, authored_path is read linearly (~1505 reads across mount + initial renders).
  assert.ok(
    authoredPathReads > 0 && authoredPathReads <= N * 8,
    `Expected O(N) authored_path reads (<= ${N * 8}, vs ${N * N} quadratic), got ${authoredPathReads}`
  );

  // Ambiguous duplicate 'el_0' must be excluded from live semantic nodes, while unique 'el_5' is present!
  const semEl = container.querySelector('[data-neoflash-role="semantic-layer"]');
  assert.ok(semEl, 'Mounted semantic layer exists');
  const labels = semEl.children.map((c) => c.getAttribute('aria-label') || c.textContent || '');
  assert.ok(labels.includes('item_5'), 'Unique depth-1 element el_5 resolves and renders in semantic layer');
  assert.ok(!labels.includes('item_0'), 'Ambiguous duplicate depth-1 element el_0 must NOT bind to either object');
  const rect = semEl.children[labels.indexOf('item_5')].style;
  assert.ok(parseFloat(rect.width) > 0 && parseFloat(rect.height) > 0);
  assert.ok(Math.abs(parseFloat(rect.left) / parseFloat(rect.width) - 50 / 8) < 1e-6, 'Uses scaled paint coverage');
  assert.equal(graphDimensionReads, 0, 'Paint coverage replaces per-instance dimension walks');
  assert.equal(fallbackScans, 0, 'An empty legacy overlay never remeasures the scene');

  const legacy = StageMod.collectProjectAccessibilityEntries(proj, 0, {
    resolveTarget: () => ({ x: 12, y: 34, width: 56, height: 78 }),
  })[0];
  assert.deepEqual([legacy.x, legacy.y, legacy.width, legacy.height], [12, 34, 56, 78],
    'Direct and legacy callers retain measured rectangles by default');

  handle.destroy();
});

// ---------------------------------------------------------------------------
// 5. RT-21: Child bundle preflight (sprite-sheet JSON/PNG & portable resource limits)
// ---------------------------------------------------------------------------
test('RT-21: failed child published bundle preflight (bad sprite-sheet JSON/PNG or resource cap) preserves prior mounted child intact', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();

  const rootProj = makeSimpleProject({ name: 'PreflightRoot', frameCount: 1 });
  const goodChildProj = makeSimpleProject({
    name: 'GoodChildV1',
    frameCount: 1,
    scripts: [{ frame: 0, source: 'trace("GOOD_V1");' }],
    resources: [
      { id: 'v1_txt', path: 'info.txt', media_type: 'text/plain', data_base64: Buffer.from('V1_ALIVE').toString('base64') },
    ],
  });

  const bundles = new Map();
  bundles.set('http://example.test/v1/bundle.json', {
    neoflash_format: 'published-bundle-v1',
    project: goodChildProj,
    sprite_sheet: { image_url: 'sheet.png', manifest_url: 'sheet.json' },
    scripts: [
      {
        language: 'action_script3',
        source: 'trace("GOOD_V1");',
        code: 'this.v1Marker = "MOUNTED_OK"; trace("GOOD_V1");',
      },
    ],
  });
  bundles.set('http://example.test/v1/sheet.png', PNG_1X1_BYTES);
  bundles.set('http://example.test/v1/sheet.json', JSON.stringify({ bitmaps: [] }));

  // V2a: corrupt sprite-sheet JSON
  bundles.set('http://example.test/v2-bad-json/bundle.json', {
    neoflash_format: 'published-bundle-v1',
    project: makeSimpleProject({ name: 'BadJsonChild', frameCount: 1 }),
    sprite_sheet: { image_url: 'sheet.png', manifest_url: 'sheet.json' },
    scripts: [],
  });
  bundles.set('http://example.test/v2-bad-json/sheet.png', PNG_1X1_BYTES);
  bundles.set('http://example.test/v2-bad-json/sheet.json', '{not valid json');

  // V2b: invalid PNG bytes in __hydratedSpriteSheet
  bundles.set('http://example.test/v2-bad-png/bundle.json', {
    neoflash_format: 'published-bundle-v1',
    project: makeSimpleProject({ name: 'BadPngChild', frameCount: 1 }),
    sprite_sheet: { image_url: 'sheet.png', manifest_url: 'sheet.json' },
    scripts: [],
  });
  bundles.set('http://example.test/v2-bad-png/sheet.png', new Uint8Array([0x00, 0x01, 0x02, 0x03]));
  bundles.set('http://example.test/v2-bad-png/sheet.json', JSON.stringify({ bitmaps: [] }));

  // V2c: exceeds 4096 portable resource count cap
  bundles.set('http://example.test/v2-too-many-res/bundle.json', {
    neoflash_format: 'published-bundle-v1',
    project: makeSimpleProject({
      name: 'TooManyResChild',
      frameCount: 1,
      resources: Array.from({ length: 4097 }, (_, i) => ({
        id: `r_${i}`,
        path: `items/f_${i}.txt`,
        media_type: 'text/plain',
        data_base64: 'YQ==',
      })),
    }),
    scripts: [],
  });

  let mountCalls = 0;
  const realPlayer = new runtimeWasm.WebPlayer(JSON.stringify(rootProj));
  const origLoaderMount = realPlayer.loader_mount_project.bind(realPlayer);
  realPlayer.loader_mount_project = (...args) => {
    mountCalls++;
    return origLoaderMount(...args);
  };

  const { host } = createRuntimeHost(root, realPlayer, [], {
    project: rootProj,
    bundle: { project: rootProj },
    net: {
      fetch: async (url) => {
        const payload = bundles.get(url);
        if (payload === undefined) {
          return { ok: false, status: 404, text: async () => 'Not found', arrayBuffer: async () => new ArrayBuffer(0) };
        }
        if (payload instanceof Uint8Array) {
          return {
            ok: true,
            status: 200,
            text: async () => Buffer.from(payload).toString('utf8'),
            arrayBuffer: async () => payload.buffer.slice(payload.byteOffset, payload.byteOffset + payload.byteLength),
          };
        }
        const str = typeof payload === 'string' ? payload : JSON.stringify(payload);
        return { ok: true, status: 200, text: async () => str, arrayBuffer: async () => Buffer.from(str, 'utf8') };
      },
    },
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const URLRequest = prog.type('flash.net.URLRequest');
    const rootClip = host.proxyFor([]);

    const loader = new Loader();
    const ioErrors = [];
    loader.contentLoaderInfo.addEventListener('ioError', (e) => ioErrors.push(e.text));
    rootClip.addChild(loader);

    loader.load(new URLRequest('http://example.test/v1/bundle.json'));
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(mountCalls, 1);
    const v1Content = loader.content;
    assert.equal(v1Content.v1Marker, 'MOUNTED_OK');

    for (const badUrl of [
      'http://example.test/v2-bad-json/bundle.json',
      'http://example.test/v2-bad-png/bundle.json',
      'http://example.test/v2-too-many-res/bundle.json',
    ]) {
      loader.load(new URLRequest(badUrl));
      await new Promise((r) => setTimeout(r, 30));
      assert.equal(mountCalls, 1, `Preflight must reject ${badUrl} BEFORE calling player.loader_mount_project`);
      assert.equal(loader.content, v1Content, `Failed replacement ${badUrl} must keep prior V1 content mounted`);
      assert.equal(v1Content.v1Marker, 'MOUNTED_OK');
    }
    assert.equal(ioErrors.length, 3, 'All 3 invalid child bundles surface clean ioError events');
  } finally {
    host.disposeFamily();
    realPlayer.free();
  }
});

// ---------------------------------------------------------------------------
// 6. RT-22: SharedObject.flushAll() preserves cross-tab saves & catches nested mutations
// ---------------------------------------------------------------------------
test('RT-22: SharedObject.flushAll() skips unchanged records so idle tabs never overwrite/delete cross-tab saves while persisting nested mutations', async () => {
  const { runtimeWasm } = await loadRustHostModules();
  const dummyProj = makeSimpleProject({ name: 'StorageAudit', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(dummyProj));

  try {
    const storeMap = new Map();
    let setCalls = 0;
    let removeCalls = 0;
    const mockStorage = {
      getItem: (k) => (storeMap.has(k) ? storeMap.get(k) : null),
      setItem: (k, v) => { setCalls++; storeMap.set(k, String(v)); },
      removeItem: (k) => { removeCalls++; storeMap.delete(k); },
    };

    const binary = ByteArrayMod.create({ wasm: runtimeWasm });
    const amf = AmfMod.create({
      binary,
      encode: (fmt, graph) => player.amf_encode(fmt, graph),
      decode: (fmt, bytes) => player.amf_decode(fmt, bytes),
    });

    const makeTabStorage = () =>
      StorageMod.create({
        amf,
        events: Events,
        storage: mockStorage,
        url: 'https://example.test/game/index.html',
        BroadcastChannel: null,
      });

    // 1. Tab A opens empty SharedObject and stays idle; Tab B saves { score: 777 }; Tab A runs flushAll() on pagehide!
    const tabA = makeTabStorage();
    const tabB = makeTabStorage();
    const soA = tabA.SharedObject.getLocal('saveSlot');
    assert.deepEqual(soA.data, {});

    const soB = tabB.SharedObject.getLocal('saveSlot');
    soB.data.score = 777;
    assert.equal(soB.flush(), 'flushed');
    assert.equal(setCalls, 1);

    removeCalls = 0;
    setCalls = 0;
    tabA.flushAll();
    assert.equal(removeCalls, 0, 'Idle empty Tab A must NOT removeItem and wipe Tab B save on pagehide!');
    assert.equal(setCalls, 0, 'Idle empty Tab A must NOT setItem on pagehide!');

    // Verify Tab C still reads Tab B's { score: 777 }!
    const tabC = makeTabStorage();
    const soC = tabC.SharedObject.getLocal('saveSlot');
    assert.equal(soC.data.score, 777);

    // 2. Tab D updates score to 999 while Tab C stays idle at 777; Tab C runs flushAll() -> must NOT overwrite 999 with 777!
    const tabD = makeTabStorage();
    const soD = tabD.SharedObject.getLocal('saveSlot');
    soD.data.score = 999;
    soD.data.profile = { coins: 10 };
    soD.flush();

    setCalls = 0;
    tabC.flushAll();
    assert.equal(setCalls, 0, 'Unchanged Tab C must NOT overwrite Tab D newer save on flushAll()');

    // 3. Nested object mutation (`soD.data.profile.coins = 250`) without setProperty or explicit flush MUST be persisted by flushAll()!
    soD.data.profile.coins = 250;
    tabD.flushAll();
    assert.equal(setCalls, 1, 'Nested mutation in soD.data.profile.coins must be detected and flushed by flushAll()');

    const tabE = makeTabStorage();
    const soE = tabE.SharedObject.getLocal('saveSlot');
    assert.equal(soE.data.score, 999);
    assert.equal(soE.data.profile.coins, 250);

    // 4. Explicit flush() and clear() remain immediate
    setCalls = 0;
    soE.flush();
    assert.equal(setCalls, 1, 'Explicit flush() still writes immediately even when unchanged');
    soE.clear();
    assert.equal(storeMap.size, 0, 'Explicit clear() deletes stored record immediately');

    for (const t of [tabA, tabB, tabC, tabD, tabE]) t.dispose();
  } finally {
    player.free();
  }
});

// ---------------------------------------------------------------------------
// 7. RT-26: Video timeline failed provisional loads preserve stream cap & active channel
// ---------------------------------------------------------------------------
test('RT-26: 70 failed timeline video loads never exhaust the 64-stream cap or destroy the active valid channel', () => {
  const targetRef = { generation: 1, id: 11 };
  const targetKey = JSON.stringify(targetRef);
  const player = {
    object_ref: () => JSON.stringify(targetRef),
    object_alive: (k) => k === targetKey,
    object_video_info: () => JSON.stringify({ width: 320, height: 180, smoothing: false, deblocking: 0 }),
  };
  const validBytes = Uint8Array.from(Buffer.from('\0\0\0\x18ftypisom\0\0\x02\0isomiso2avc1mp41', 'binary'));
  const net = {
    mediaSource(p) {
      if (p === 'media/good1.mp4' || p === 'media/good2.mp4') {
        return { kind: 'resource', bytes: validBytes.slice(), mediaType: 'video/mp4', length: validBytes.length };
      }
      throw new Error(`Missing video asset: ${p}`);
    },
  };
  const proxies = new Map();
  const references = new WeakMap();
  const proxyForRef = (ref) => {
    const key = JSON.stringify(ref);
    if (!proxies.has(key)) {
      const obj = {};
      proxies.set(key, obj);
      references.set(obj, { key, objectRef: ref });
    }
    return proxies.get(key);
  };
  const createdMedia = [];
  const video = VideoMod.create({
    player,
    net,
    events: Events,
    referenceOf: (t) => references.get(t),
    proxyForRef,
    resourcePath: (id) => {
      if (id === 'good1') return 'media/good1.mp4';
      if (id === 'good2') return 'media/good2.mp4';
      if (id === 'broken') return 'media/missing.mp4';
      return null;
    },
    createVideo() {
      const listeners = new Map();
      const el = {
        muted: false,
        volume: 1,
        paused: true,
        readyState: 2,
        videoWidth: 320,
        videoHeight: 180,
        duration: 5,
        currentTime: 0,
        src: '',
        disposedSrc: false,
        addEventListener(t, fn) { if (!listeners.has(t)) listeners.set(t, []); listeners.get(t).push(fn); },
        removeEventListener(t, fn) { const l = listeners.get(t) || []; const i = l.indexOf(fn); if (i >= 0) l.splice(i, 1); },
        setAttribute() {},
        removeAttribute() { this.disposedSrc = true; },
        load() {
          for (const fn of [...(listeners.get('loadedmetadata') || [])]) fn();
          for (const fn of [...(listeners.get('loadeddata') || [])]) fn();
        },
        play() { this.paused = false; return Promise.resolve(); },
        pause() { this.paused = true; },
      };
      createdMedia.push(el);
      return el;
    },
    createCanvas: (w, h) => ({ width: w, height: h, getContext: () => ({ drawImage() {} }) }),
    createObjectURL: () => 'blob:good-video',
    revokeObjectURL() {},
    isUserGesture: () => true,
  });

  // 1. Start valid channel 'ch-0'
  const baseCmd = {
    op: 'seek_and_present',
    channel: 'ch-0',
    target_path: ['vid'],
    layer_id: 'l1',
    resource: 'good1',
    target_time_ms: 0,
    playing: true,
    muted: true,
    loop_video: false,
  };
  video.timeline([baseCmd]);
  assert.equal(video._as3Hook.streamRecords.size, 1);
  const firstMedia = createdMedia[0];
  assert.equal(firstMedia.disposedSrc, false);

  // 2. Attempt 70 failing replacements on 'ch-0' (both load() failures and missing resource failures)
  for (let i = 0; i < 70; i++) {
    assert.throws(
      () => video.timeline([{ ...baseCmd, resource: i % 2 === 0 ? 'broken' : 'nonexistent' }]),
      /Missing video asset|missing from the publication/
    );
  }

  // Stream records must still be 1 (no leaked provisional records), and original channel is STILL alive!
  assert.equal(video._as3Hook.streamRecords.size, 1, 'Failed provisional loads must be deleted from streamRecords');
  assert.equal(firstMedia.disposedSrc, false, 'Prior valid video channel must NOT be retired when replacement fails');
  video.timeline([{ ...baseCmd, target_time_ms: 2000 }]);
  assert.equal(firstMedia.currentTime, 2, 'Original channel still seeks cleanly after 70 failed replacements');

  // 3. Valid replacement to 'good2' succeeds cleanly
  video.timeline([{ ...baseCmd, resource: 'good2', target_time_ms: 500 }]);
  assert.equal(video._as3Hook.streamRecords.size, 1);
  assert.equal(firstMedia.disposedSrc, true, 'Old channel retires only after new channel loads cleanly');

  video.dispose();
});

// ---------------------------------------------------------------------------
// 8. RT-30: Password masking across DOM inputs, multiline textareas, dynamic spans, islands, buttons, and stage.js a11y
// ---------------------------------------------------------------------------
test('RT-30: display_as_password masks multiline <textarea>, dynamic DOM text spans, buttons, canvas islands, and stage.js accessibility labels while blocking copy/cut', () => {
  const fakeDoc = createFakeDocument();
  const surfaceEl = fakeDoc.createElement('div');
  fakeDoc.body.appendChild(surfaceEl);

  const secretSingle = 'SingleSecret!';
  const secretMulti = 'line1\nsec🔒ret';
  const secretDyn = 'DynPass🔒99';

  const rootRef = { id: 1, generation: 1 };
  const singleRef = { id: 2, generation: 1 };
  const multiRef = { id: 3, generation: 1 };
  const dynRef = { id: 4, generation: 1 };
  const btnRef = { id: 5, generation: 1 };
  const islandOwnerRef = { id: 6, generation: 1 };

  let multiFieldState = {
    text: secretMulti,
    revision: 1,
    field_type: 'input',
    multiline: true,
    word_wrap: true,
    selectable: true,
    display_as_password: true,
    selection_begin: 0,
    selection_end: 0,
    caret: 0,
    caret_index: 0,
    format: { font: 'Arial', size: 14, color: 0x000000 },
    box: { width: 160, height: 60 },
  };

  const committedInputs = [];
  const domHost = DomLayoutMod.createDomStageHost({
    document: fakeDoc,
    surface: surfaceEl,
    project: { width: 640, height: 480, background: [255, 255, 255, 255] },
    proxyForRef: (ref) => ({ __ref: ref }),
    referenceOf: (p) => (p?.__ref ? { key: JSON.stringify(p.__ref), objectRef: p.__ref } : null),
    getDisplay: () => ({ alive: () => true }),
    getTextHost: () => ({
      info: () => multiFieldState,
      update: () => {},
      bounds: () => ({ left: 0, top: 0, right: 140, bottom: 28 }),
    }),
    player: {
      object_text_input: (_key, rawReq) => {
        const req = JSON.parse(rawReq);
        committedInputs.push(req);
        const nextText = multiFieldState.text.slice(0, req.begin) + req.text + multiFieldState.text.slice(req.end);
        multiFieldState = {
          ...multiFieldState,
          text: nextText,
          revision: multiFieldState.revision + 1,
          caret_index: req.begin + req.text.length,
        };
        return JSON.stringify(multiFieldState);
      },
    },
    paintCanvasIsland: () => ({ left: 0, top: 0, width: 100, height: 40 }),
  });

  const makePasswordDraw = (owner, fieldOverrides, extra = {}) => ({
    element_id: `el-${owner.id}`,
    name: '',
    instance_path: [],
    layer_id: 'l1',
    transform: [1, 0, 0, 1, 10, 10],
    alpha: 1,
    owner_ref: owner,
    clip_ids: [],
    filter_id: null,
    ...extra,
    kind: {
      type: 'text_field',
      field: {
        text: '',
        revision: 1,
        field_type: 'dynamic',
        multiline: false,
        word_wrap: false,
        selectable: true,
        display_as_password: true,
        format: { font: 'Arial', size: 14, color: 0x111111 },
        box: { width: 140, height: 28 },
        ...fieldOverrides,
      },
    },
  });

  domHost.render({
    snapshot: {
      objects: [
        { object_ref: rootRef, parent_ref: null, owner: 'movie_clip', name: 'root', world: [1, 0, 0, 1, 0, 0], on_stage: true },
        { object_ref: singleRef, parent_ref: rootRef, owner: 'text', name: 'pwdSingle', world: [1, 0, 0, 1, 0, 0], on_stage: true },
        { object_ref: multiRef, parent_ref: rootRef, owner: 'text', name: 'pwdMulti', world: [1, 0, 0, 1, 0, 0], on_stage: true },
        { object_ref: dynRef, parent_ref: rootRef, owner: 'text', name: 'pwdDyn', world: [1, 0, 0, 1, 0, 0], on_stage: true },
        { object_ref: btnRef, parent_ref: rootRef, owner: 'button', name: 'submitBtn', world: [1, 0, 0, 1, 0, 0], on_stage: true, input: { button_enabled: true } },
        { object_ref: islandOwnerRef, parent_ref: rootRef, owner: 'movie_clip', name: 'filteredClip', world: [1, 0, 0, 1, 0, 0], on_stage: true },
      ],
      draws: [
        makePasswordDraw(singleRef, { text: secretSingle, field_type: 'input', multiline: false }),
        makePasswordDraw(multiRef, multiFieldState),
        makePasswordDraw(dynRef, {
          text: secretDyn,
          field_type: 'dynamic',
          format_runs: [{ begin: 0, end: secretDyn.length, format: { bold: true } }],
        }),
        makePasswordDraw(btnRef, { text: 'BtnSecretPass', field_type: 'dynamic' }),
        makePasswordDraw(islandOwnerRef, { text: 'IslandSecretPass', field_type: 'dynamic' }, { filter_id: 1 }),
      ],
      semantics: [],
      clips: [],
      filter_groups: [{ id: 1, owner_ref: islandOwnerRef, filters: [{ type: 'blur', blur_x: 4, blur_y: 4 }] }],
    },
    semantics: [],
    width: 640,
    height: 480,
    originX: 0,
    originY: 0,
    scale: { x: 1, y: 1 },
  });

  // 1. Single-line input -> <input type="password">, copy/cut blocked, no cleartext aria-label
  const inputs = surfaceEl.querySelectorAll('input');
  assert.equal(inputs.length, 1);
  assert.equal(inputs[0].type, 'password');
  assert.ok(!String(inputs[0].getAttribute('aria-label') || '').includes(secretSingle));
  const singleCopyEvt = { type: 'copy', bubbles: true, cancelable: true };
  inputs[0].dispatchEvent(singleCopyEvt);
  assert.equal(singleCopyEvt.defaultPrevented, true, 'copy on password <input> must be prevented');

  // 2. Multiline password -> <textarea> value is 100% masked ('*****\n********'), copy/cut blocked, edits commit cleanly
  const textareas = surfaceEl.querySelectorAll('textarea');
  assert.equal(textareas.length, 1);
  assert.equal(textareas[0].value, '*****\n********', 'Multiline password <textarea>.value must never expose cleartext');
  assert.ok(!textareas[0].value.includes('sec'));
  const multiCutEvt = { type: 'cut', bubbles: true, cancelable: true };
  textareas[0].dispatchEvent(multiCutEvt);
  assert.equal(multiCutEvt.defaultPrevented, true, 'cut on multiline password <textarea> must be prevented');

  // Simulate typing '!' at the end of multiline password <textarea>
  textareas[0].value = '*****\n********!';
  textareas[0].selectionStart = textareas[0].value.length;
  textareas[0].selectionEnd = textareas[0].value.length;
  textareas[0].dispatchEvent({ type: 'input', bubbles: true });
  assert.equal(committedInputs.length, 1);
  assert.equal(committedInputs[0].text, '!');
  assert.equal(multiFieldState.text, 'line1\nsec🔒ret!');
  assert.equal(textareas[0].value, '*****\n*********', 'Committed edit re-masks <textarea>.value immediately');

  // 3. Dynamic password TextField -> masked '*', userSelect='none', copy prevented, no aria-label leak
  const dynNodes = surfaceEl.querySelectorAll('.nf-dom-text');
  assert.ok(dynNodes.length >= 1);
  const dynNode = dynNodes.find((n) => String(n.getAttribute('data-nf-id') || '').includes(JSON.stringify(dynRef)));
  assert.ok(dynNode);
  const spanTexts = (dynNode.children || []).map((c) => c.textContent).join('');
  assert.equal(spanTexts, '*'.repeat(secretDyn.length), 'Dynamic password spans must mask every UTF-16 code unit with "*"');
  assert.equal(dynNode.style.userSelect, 'none');
  assert.equal(dynNode.getAttribute('aria-label'), null, 'Dynamic password element must not auto-populate aria-label');
  const dynCopyEvt = { type: 'copy', bubbles: true, cancelable: true };
  dynNode.dispatchEvent(dynCopyEvt);
  assert.equal(dynCopyEvt.defaultPrevented, true, 'copy on dynamic password text element must be prevented');

  // 4. Button and canvas island must NOT scrape password child text into aria-label
  for (const btn of surfaceEl.querySelectorAll('button')) {
    assert.ok(!String(btn.getAttribute('aria-label') || '').includes('BtnSecretPass'));
  }
  for (const isl of surfaceEl.querySelectorAll('.nf-dom-canvas-island')) {
    assert.ok(!String(isl.getAttribute('aria-label') || '').includes('IslandSecretPass'));
  }
  domHost.dispose();

  // 5. stage.js collectProjectAccessibilityEntries must never leak password text via own text, aria_labelled_by, or aria_described_by
  const a11yProj = makeSimpleProject({
    name: 'PwdA11yStage',
    frameCount: 1,
    elements: [
      {
        id: 'pwd_box',
        name: 'passwordInput',
        transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, alpha: 1 },
        kind: {
          type: 'text_box',
          text: 'AuthoredRawPassword',
          format: { fieldOptions: { field_type: 'input', password: true } },
        },
      },
      {
        id: 'other_btn',
        name: 'loginButton',
        transform: { x: 0, y: 40, scale_x: 1, scale_y: 1, rotation: 0, alpha: 1 },
        extended_accessibility: {
          role: 'button',
          aria_labelled_by: 'pwd_box',
          aria_described_by: 'pwd_box',
        },
        kind: { type: 'rectangle', width: 80, height: 24, fill: [0, 0, 0, 255], stroke: [0, 0, 0, 0], stroke_width: 0 },
      },
    ],
  });
  const a11yEntries = StageMod.collectProjectAccessibilityEntries(a11yProj, 0, {
    resolveTarget: (el) => (el.id === 'pwd_box' ? { text: 'RuntimeRawSecret', displayAsPassword: true } : null),
  });
  for (const entry of a11yEntries) {
    assert.ok(!entry.ariaLabel.includes('AuthoredRawPassword'), `ariaLabel leaked authored password: ${entry.ariaLabel}`);
    assert.ok(!entry.ariaLabel.includes('RuntimeRawSecret'), `ariaLabel leaked runtime password: ${entry.ariaLabel}`);
    assert.ok(!entry.ariaDescription.includes('AuthoredRawPassword'), `ariaDescription leaked password: ${entry.ariaDescription}`);
  }
});

// ---------------------------------------------------------------------------
// 9. RT-41 + RT-42 + RT-43: FTE GroupElement atomicity, Stage3D reset generation, and IME cancel
// ---------------------------------------------------------------------------
test('RT-41, RT-42, RT-43: FTE GroupElement atomic validation, Stage3D post-reset wrapper isolation, and IME compositionAbandoned across compositionend', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();
  const proj = makeSimpleProject({ name: 'FteStage3dImeAudit', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(proj));
  const { host } = createRuntimeHost(root, player, [], { project: proj, bundle: { project: proj } });

  try {
    let prog = host.program();

    // --- RT-41: GroupElement atomic validation & hierarchy integrity ---
    const ElementFormat = prog.type('flash.text.engine.ElementFormat');
    const TextElement = prog.type('flash.text.engine.TextElement');
    const GroupElement = prog.type('flash.text.engine.GroupElement');
    const TextBlock = prog.type('flash.text.engine.TextBlock');

    const fmt = new ElementFormat();
    const t1 = new TextElement('Alpha', fmt);
    const t2 = new TextElement('Beta', fmt);
    const tForeign = new TextElement('Foreign', fmt);
    const g1 = new GroupElement([t1, t2], fmt);
    const g2 = new GroupElement([tForeign], fmt);
    const tb = new TextBlock(g1);

    assert.equal(g1.rawText, 'AlphaBeta');
    assert.equal(t1.groupElement, g1);
    assert.equal(t1.textBlock, tb);
    assert.equal(tForeign.groupElement, g2);

    // Rejected edits must throw BEFORE detaching g1's existing children or mutating rawText!
    assert.throws(() => g1.setElements(12345), TypeError);
    assert.throws(() => g1.setElements([new TextElement('Ok', fmt), {}]), TypeError);
    assert.throws(() => g1.setElements([tForeign]), /ArgumentError/);
    const dup = new TextElement('Dup', fmt);
    assert.throws(() => g1.setElements([dup, dup]), /ArgumentError/);
    assert.throws(() => g1.replaceElements(0, 1, [tForeign]), /ArgumentError/);
    assert.throws(() => g1.replaceElements(0, 1, [g1]), /ArgumentError/);
    assert.throws(() => g1.replaceElements(1, 2, [t1]), /ArgumentError/); // t1 is at index 0 (not in [1,2))
    assert.throws(() => g1.replaceElements(-1, 1, []), /RangeError/);

    // Verify zero corruption on g1, t1, t2, tb, and g2!
    assert.equal(g1.elementCount, 2);
    assert.equal(g1.getElementAt(0), t1);
    assert.equal(g1.getElementAt(1), t2);
    assert.equal(t1.groupElement, g1);
    assert.equal(t2.groupElement, g1);
    assert.equal(t1.textBlock, tb);
    assert.equal(t2.textBlock, tb);
    assert.equal(g1.rawText, 'AlphaBeta');
    assert.equal(tForeign.groupElement, g2);
    assert.equal(g2.elementCount, 1);

    // Ancestor cycle check on nested group
    const subGroup = g1.groupElements(0, 2);
    assert.equal(subGroup.groupElement, g1);
    assert.throws(() => subGroup.replaceElements(0, 0, [g1]), /ArgumentError/);
    g1.ungroupElements(0);
    assert.equal(subGroup.groupElement, null);
    assert.equal(subGroup.textBlock, null);
    assert.equal(subGroup.rawText, '');
    assert.equal(g1.rawText, 'AlphaBeta');

    // Valid in-place reorder works cleanly
    const removed = g1.replaceElements(0, 2, [t2, t1]);
    assert.equal(removed.length, 2);
    assert.equal(g1.rawText, 'BetaAlpha');

    // Detaching a nested GroupElement clears textBlock across its descendants
    const sub2 = g1.groupElements(0, 2);
    assert.equal(t1.textBlock, tb);
    g1.replaceElements(0, 1, []);
    assert.equal(sub2.textBlock, null);
    assert.equal(t1.textBlock, null);
    assert.equal(t1.textBlockBeginIndex, -1);
    assert.equal(t1.groupElement, sub2);

    // --- RT-43: IME compositionAbandoned suppresses trailing compositionend ---
    const IME = prog.type('flash.system.IME');
    const Sprite = prog.type('flash.display.Sprite');
    IME.enabled = true;

    const imeEvents = [];
    const imeClient = new Sprite();
    host.proxyFor([]).addChild(imeClient);
    Object.assign(imeClient, {
      compositionStartIndex: 0,
      compositionEndIndex: 0,
      selectionAnchorIndex: 0,
      selectionActiveIndex: 0,
      verticalTextLayout: false,
      updateComposition(text, _attrs, s, e) { imeEvents.push(['update', text, s, e]); },
      confirmComposition(text, isAuto) { imeEvents.push(['confirm', text, Boolean(isAuto)]); },
      getTextBounds() { return { x: 0, y: 0, width: 40, height: 16 }; },
      getTextInRange() { return ''; },
      selectRange(a, b) { imeEvents.push(['select', a, b]); },
    });
    const stageCtrl = host.stage();
    stageCtrl.changeFocus(imeClient);

    stageCtrl.handleComposition('compositionstart', { data: 'k' }, imeClient);
    stageCtrl.handleComposition('compositionupdate', { data: 'ka' }, imeClient);
    IME.compositionAbandoned();
    // Late compositionupdate + trailing compositionend for the abandoned session must NOT confirm 'ka'!
    stageCtrl.handleComposition('compositionupdate', { data: 'kan' }, imeClient);
    stageCtrl.handleComposition('compositionend', { data: 'ka' }, imeClient);
    assert.equal(
      imeEvents.some((e) => e[0] === 'confirm'),
      false,
      `Abandoned IME session must never call confirmComposition on trailing compositionend: ${JSON.stringify(imeEvents)}`
    );

    // Next composition session on the same client MUST confirm normally!
    imeEvents.length = 0;
    stageCtrl.handleComposition('compositionstart', { data: 'n' }, imeClient);
    stageCtrl.handleComposition('compositionend', { data: 'ni' }, imeClient);
    assert.deepEqual(
      imeEvents.filter((e) => e[0] === 'confirm'),
      [['confirm', 'ni', false]],
      'Subsequent IME composition after a cancelled session commits normally'
    );
    stageCtrl.changeFocus(null);

    // --- RT-42: Stage3D / Context3D / resource wrappers stamped with reset generation ---
    const s3dBefore = stageCtrl.stage.stage3Ds[0];
    s3dBefore.requestContext3D('auto', 'baseline');
    const ctx1 = s3dBefore.context3D;
    assert.ok(ctx1);
    ctx1.configureBackBuffer(64, 64, 0, true);
    const vb1 = ctx1.createVertexBuffer(3, 3);
    const ib1 = ctx1.createIndexBuffer(3);
    const prog1 = ctx1.createProgram();
    const tex1 = ctx1.createTexture(4, 4, 'bgra', false);

    // Reset the runtime project -> Rust Stage3dArena resets numeric IDs back to 1!
    host.resetProject();
    prog = host.program();

    const s3dAfter = host.stage().stage.stage3Ds[0];
    s3dAfter.requestContext3D('auto', 'baseline');
    const ctx2 = s3dAfter.context3D;
    assert.ok(ctx2);
    ctx2.configureBackBuffer(64, 64, 0, true);
    const vb2 = ctx2.createVertexBuffer(3, 3);
    const ib2 = ctx2.createIndexBuffer(3);

    // Stale pre-reset dispose() calls MUST be safe no-ops and NEVER dispose ctx2 or vb2/ib2!
    ctx1.dispose();
    vb1.dispose();
    ib1.dispose();
    prog1.dispose();
    tex1.dispose();

    assert.equal(ctx1.driverInfo, 'Disposed');
    assert.equal(s3dBefore.context3D, null);
    assert.throws(() => s3dBefore.requestContext3D('auto', 'baseline'), /IllegalOperationError/);
    assert.throws(() => ctx1.clear(1, 0, 0, 1), /IllegalOperationError/);
    assert.throws(() => ctx2.setVertexBufferAt(0, vb1, 0, 'float3'), /IllegalOperationError/);

    // Fresh post-reset ctx2 and its resources remain 100% functional!
    assert.notEqual(ctx2.driverInfo, 'Disposed');
    vb2.uploadFromVector([0, 0, 0, 1, 0, 0, 0, 1, 0], 0, 3);
    ib2.uploadFromVector([0, 1, 2], 0, 3);
    ctx2.clear(0.2, 0.4, 0.8, 1.0);
    ctx2.present();
  } finally {
    host.disposeFamily();
    player.free();
  }
});

// ---------------------------------------------------------------------------
// 10. RT-46: Context-menu Cut, Copy, Paste, Clear/Delete, password/editability guards, and Undo
// ---------------------------------------------------------------------------
test('RT-46: text context menu treats collapsed caret Cut/Clear/Copy as no-ops, enforces input/selectable/password rules, and supports Undo', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();
  const proj = makeSimpleProject({ name: 'ContextMenuTextAudit', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(proj));
  const menuDoc = createFakeDocument();
  const menuContainer = menuDoc.createElement('div');
  menuDoc.body.appendChild(menuContainer);

  const { host } = createRuntimeHost(root, player, [], {
    project: proj,
    bundle: { project: proj },
    as3MediaEvents: { document: menuDoc, menuContainer },
  });

  try {
    const prog = host.program();
    const TextField = prog.type('flash.text.TextField');
    const ContextMenu = prog.type('flash.ui.ContextMenu');
    const rootClip = host.proxyFor([]);
    const mediaEvents = host.mediaEvents();
    const stageCtrl = host.stage();

    const makeMenu = () => {
      const cm = new ContextMenu();
      cm.clipboardMenu = true;
      cm.clipboardItems.cut = true;
      cm.clipboardItems.copy = true;
      cm.clipboardItems.paste = true;
      cm.clipboardItems.clear = true;
      cm.clipboardItems.selectAll = true;
      return cm;
    };

    const clickMenuAction = (target, actionAttr) => {
      const dom = mediaEvents.openContextMenu({ clientX: 10, clientY: 10 }, target);
      assert.ok(dom, 'Context menu opened');
      const btn = dom.querySelectorAll('[role="menuitem"]').find((b) => b.getAttribute('data-action') === actionAttr);
      assert.ok(btn, `Expected menu button [data-action="${actionAttr}"]`);
      btn.click();
    };

    // 1. Editable input TextField with COLLAPSED caret (selectionBeginIndex === selectionEndIndex):
    // Cut, Clear, Delete, and Copy MUST be no-ops (never wiping the entire field)!
    const inputTf = new TextField();
    inputTf.type = 'input';
    inputTf.text = 'Keep This Text';
    inputTf.setSelection(4, 4);
    inputTf.contextMenu = makeMenu();
    rootClip.addChild(inputTf);
    stageCtrl.changeFocus(inputTf);

    clickMenuAction(inputTf, 'cut');
    assert.equal(inputTf.text, 'Keep This Text', 'Collapsed-caret Cut must NOT wipe the TextField');
    clickMenuAction(inputTf, 'clear');
    assert.equal(inputTf.text, 'Keep This Text', 'Collapsed-caret Clear must NOT wipe the TextField');
    mediaEvents.executeClipboardMenuAction('delete', inputTf);
    assert.equal(inputTf.text, 'Keep This Text', 'Collapsed-caret Delete must NOT wipe the TextField');

    // 2. Dynamic (non-editable) TextField: Cut, Clear, and Paste are no-ops; Copy copies selection
    const dynTf = new TextField();
    dynTf.type = 'dynamic';
    dynTf.text = 'Dynamic Content';
    dynTf.setSelection(0, 7);
    dynTf.contextMenu = makeMenu();
    rootClip.addChild(dynTf);
    stageCtrl.changeFocus(dynTf);

    clickMenuAction(dynTf, 'copy'); // copies 'Dynamic'
    clickMenuAction(dynTf, 'cut');
    assert.equal(dynTf.text, 'Dynamic Content', 'Cut on dynamic TextField must be a no-op');
    clickMenuAction(dynTf, 'clear');
    assert.equal(dynTf.text, 'Dynamic Content', 'Clear on dynamic TextField must be a no-op');
    clickMenuAction(dynTf, 'paste');
    assert.equal(dynTf.text, 'Dynamic Content', 'Paste on dynamic TextField must be a no-op');

    // 3. Password input TextField: Copy and Cut are blocked; Clear on non-empty selection works + Undo!
    const pwdTf = new TextField();
    pwdTf.type = 'input';
    pwdTf.displayAsPassword = true;
    pwdTf.text = 'TopSecret99';
    pwdTf.setSelection(0, 9);
    pwdTf.contextMenu = makeMenu();
    rootClip.addChild(pwdTf);
    stageCtrl.changeFocus(pwdTf);

    clickMenuAction(pwdTf, 'copy');
    clickMenuAction(pwdTf, 'cut');
    assert.equal(pwdTf.text, 'TopSecret99', 'Cut on password TextField must be blocked');
    // Verify clipboard still holds 'Dynamic' (NOT 'TopSecret') by pasting into inputTf!
    stageCtrl.changeFocus(inputTf);
    inputTf.setSelection(4, 4);
    clickMenuAction(inputTf, 'paste');
    assert.equal(inputTf.text, 'KeepDynamic This Text', 'Password Copy/Cut did not overwrite clipboard with secret');

    // Undo the paste via Ctrl+Z keydown!
    menuDoc.dispatchEvent({ type: 'keydown', key: 'z', ctrlKey: true, shiftKey: false, altKey: false, preventDefault() {} });
    assert.equal(inputTf.text, 'Keep This Text', 'Ctrl+Z undoes context-menu Paste on native TextField');
    assert.equal(inputTf.selectionBeginIndex, 4);
    assert.equal(inputTf.selectionEndIndex, 4);

    // 4. Non-empty selection Cut + context-menu Undo item restores text & selection!
    inputTf.setSelection(0, 5);
    clickMenuAction(inputTf, 'cut');
    assert.equal(inputTf.text, 'This Text');
    assert.equal(inputTf.selectionBeginIndex, 0);
    assert.equal(inputTf.selectionEndIndex, 0);

    clickMenuAction(inputTf, 'undo');
    assert.equal(inputTf.text, 'Keep This Text', 'Context-menu Undo item restores cut text');
    assert.equal(inputTf.selectionBeginIndex, 0);
    assert.equal(inputTf.selectionEndIndex, 5);
  } finally {
    host.disposeFamily();
    player.free();
  }
});

// ===========================================================================
// WAVE 2 REGRESSION TESTS (RT-06, 10, 11, 12, 13, 14, 15, 16, 17, 18, 28, 54, 55, 80, 85)
// ===========================================================================

// ---------------------------------------------------------------------------
// 11. RT-06: WebPlayer.reset() preserves authored __pub* / __nfpub_* IDs while evicting mounted children
// ---------------------------------------------------------------------------
test('RT-06: WebPlayer.reset() preserves authored __pub* and __nfpub_* symbols/resources while evicting dynamically mounted child bundles', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();

  const rootProj = makeSimpleProject({
    name: 'AuthoredBaselineRoot',
    frameCount: 2,
    resources: [
      { id: '__pub_authored_res', path: 'authored_pub.txt', media_type: 'text/plain', data_base64: Buffer.from('KEEP_PUB').toString('base64') },
      { id: '__nfpub_1_authored_res', path: 'authored_nfpub.txt', media_type: 'text/plain', data_base64: Buffer.from('KEEP_NFPUB').toString('base64') },
    ],
  });
  rootProj.symbols.push(
    {
      id: '__pub_authored_sym',
      name: 'PubAuthoredClip',
      kind: 'movie_clip',
      linkage_id: 'PubAuthoredLink',
      timeline: { frame_count: 1, layers: [{ id: 'l_p', name: 'L', visible: true, locked: false, keyframes: [{ frame: 0, label: '', tween: null, elements: [] }] }], scripts: [] },
    },
    {
      id: '__nfpub_1_authored_sym',
      name: 'NfPubAuthoredClip',
      kind: 'movie_clip',
      linkage_id: 'NfPubAuthoredLink',
      timeline: { frame_count: 1, layers: [{ id: 'l_n', name: 'L', visible: true, locked: false, keyframes: [{ frame: 0, label: '', tween: null, elements: [] }] }], scripts: [] },
    }
  );

  const childProj = makeSimpleProject({
    name: 'DynamicChildBundle',
    frameCount: 1,
    resources: [
      { id: 'child_dyn_res', path: 'child_dyn.txt', media_type: 'text/plain', data_base64: Buffer.from('CHILD_TEMP').toString('base64') },
    ],
  });
  childProj.symbols.push({
    id: 'child_dyn_sym',
    name: 'ChildDynClip',
    kind: 'movie_clip',
    linkage_id: 'ChildTempLink',
    timeline: { frame_count: 1, layers: [{ id: 'l_c', name: 'L', visible: true, locked: false, keyframes: [{ frame: 0, label: '', tween: null, elements: [] }] }], scripts: [] },
  });

  const player = new runtimeWasm.WebPlayer(JSON.stringify(rootProj));
  const { host } = createRuntimeHost(root, player, [], {
    project: rootProj,
    bundle: { project: rootProj },
    net: {
      fetch: async (url) => {
        if (url === 'http://example.test/dyn/bundle.json') {
          const text = JSON.stringify({ neoflash_format: 'published-bundle-v1', project: childProj, scripts: [] });
          const bytes = new TextEncoder().encode(text);
          return { ok: true, status: 200, text: async () => text, arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) };
        }
        return { ok: false, status: 404, text: async () => 'Not found', arrayBuffer: async () => new ArrayBuffer(0) };
      },
    },
  });

  try {
    host.dispatchScripts();
    const LoaderCtor = host.loader().Loader;
    const holder = new LoaderCtor();
    host.proxyFor([]).addChild(holder);
    await host.loader().loadPublish('http://example.test/dyn/bundle.json', holder);
    assert.ok(rootProj.resources.some((r) => r.path.includes('child_dyn.txt')), 'Child resource mounted before reset');

    // Reset the player/project!
    host.resetProject();

    // Both authored linkage symbols (__pub_authored_sym and __nfpub_1_authored_sym) MUST still instantiate!
    const refPub = JSON.parse(player.create_linked('PubAuthoredLink'));
    const refNfPub = JSON.parse(player.create_linked('NfPubAuthoredLink'));
    assert.equal(player.object_alive(JSON.stringify(refPub)), true, '__pub_authored_sym preserved across reset()');
    assert.equal(player.object_alive(JSON.stringify(refNfPub)), true, '__nfpub_1_authored_sym preserved across reset()');

    // Authored resources remain intact while dynamic child resources are evicted
    const pathsAfterReset = rootProj.resources.map((r) => r.path);
    assert.deepEqual(pathsAfterReset, ['authored_pub.txt', 'authored_nfpub.txt']);
  } finally {
    host.disposeFamily();
    player.free();
  }
});

// ---------------------------------------------------------------------------
// 12. RT-10 & RT-11: Linear rich-paste text run sweep & zero-clone Stage3D dimensions
// ---------------------------------------------------------------------------
test('RT-10 & RT-11: single-line rich-paste strips newlines with O(G + R) run canonicalization and Stage3D queries dimensions without cloning buffers', async () => {
  const { runtimeWasm } = await loadRustHostModules();

  // Part A (RT-10): WebPlayer.object_text_rich_input with single-line newline stripping + overlapping runs
  const proj = makeSimpleProject({ name: 'TextBridgeLinear', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(proj));
  const { createRuntimeHost } = await loadRustHostModules();
  const { host } = createRuntimeHost(root, player, [], { project: proj, bundle: { project: proj } });
  try {
    host.dispatchScripts();
    const TextField = host.program().type('flash.text.TextField');
    const tf = new TextField();
    tf.type = 'input';
    tf.multiline = false;
    host.proxyFor([]).addChild(tf);
    const snap = JSON.parse(player.runtime_snapshot_json());
    const tfNode = snap.objects.find((o) => o.owner === 'text');
    const tfKey = JSON.stringify(tfNode.object_ref);
    const info = JSON.parse(player.object_text_info(tfKey));

    // Paste "AB\nCD" x 100 with 200 overlapping runs (first-matching run priority per canonicalize_format_runs)
    const chunks = [];
    const runs = [];
    let u16Pos = 0;
    for (let i = 0; i < 100; i++) {
      chunks.push('AB\nCD');
      runs.push({ start: u16Pos, end: u16Pos + 2, format: { ...info.default_format, bold: true, italic: false } });
      runs.push({ start: u16Pos, end: u16Pos + 5, format: { ...info.default_format, bold: false, italic: true } });
      u16Pos += 5;
    }
    const updated = JSON.parse(
      player.object_text_rich_input(
        tfKey,
        JSON.stringify({
          expected_revision: info.revision,
          begin: 0,
          end: 0,
          text: chunks.join(''),
          runs,
        })
      )
    );
    assert.equal(updated.text.includes('\n'), false, 'Single-line paste strips newlines');
    assert.equal(updated.text.length, 400, '100 * "ABCD" = 400 chars');
    assert.equal(updated.format_runs.length, 200, '200 alternating remapped runs after newline stripping');
    assert.equal(updated.format_runs[0].start, 0);
    assert.equal(updated.format_runs[0].end, 2);
    assert.equal(updated.format_runs[0].format.bold, true);
    assert.equal(updated.format_runs[1].start, 2);
    assert.equal(updated.format_runs[1].end, 4);
    assert.equal(updated.format_runs[1].format.italic, true);
    host.text()?.invalidateCache?.();
    const fmt0 = tf.getTextFormat(0, 2);
    const fmt1 = tf.getTextFormat(2, 4);
    assert.equal(fmt0.bold, true);
    assert.equal(fmt0.italic, false);
    assert.equal(fmt1.bold, false);
    assert.equal(fmt1.italic, true);
  } finally {
    host.disposeFamily();
    player.free();
  }

  // Part B (RT-11): As3Fte3dKernel presented_width/height & backbuffer_width/height
  const kernel = new runtimeWasm.As3Fte3dKernel();
  try {
    const ctxId = kernel.create_context('auto', 'baseline');
    kernel.configure_back_buffer(ctxId, 320, 240, 0, true);
    assert.equal(kernel.backbuffer_width(ctxId), 320);
    assert.equal(kernel.backbuffer_height(ctxId), 240);
    kernel.clear(ctxId, 0.2, 0.4, 0.6, 1.0, 1.0, 0, 0xffffffff);
    kernel.present(ctxId);
    assert.equal(kernel.presented_width(ctxId), 320);
    assert.equal(kernel.presented_height(ctxId), 240);

    // Resize backbuffer before next present: presented stays 320x240 while backbuffer is 640x480
    kernel.configure_back_buffer(ctxId, 640, 480, 0, true);
    assert.equal(kernel.presented_width(ctxId), 320);
    assert.equal(kernel.presented_height(ctxId), 240);
    assert.equal(kernel.backbuffer_width(ctxId), 640);
    assert.equal(kernel.backbuffer_height(ctxId), 480);
  } finally {
    kernel.free();
  }
});

// ---------------------------------------------------------------------------
// 13. RT-14: Zero-copy offset IExternalizable reader with IDataInput WeakMap registration
// ---------------------------------------------------------------------------
test('RT-14: AMF and SOL IExternalizable.readExternal use zero-copy scoped input passing IDataInput.__nfIs checks without allocating ByteArrays', async () => {
  const { runtimeWasm } = await loadRustHostModules();

  // Configure ByteArrayMod with maxArrays: 1 — prove decode + readExternal allocates ZERO ByteArrays!
  const binary = ByteArrayMod.create({ wasm: runtimeWasm, maxArrays: 1 });
  const amf = AmfMod.create({
    binary,
    encode: (fmt, graph) => runtimeWasm.amf_encode(fmt, graph),
    decode: (fmt, bytes) => runtimeWasm.amf_decode(fmt, bytes),
    decodeExt: (fmt, bytes, cb) => runtimeWasm.amf_decode_ext(fmt, bytes, cb),
    encodeSol: (fmt, name, graph) => runtimeWasm.sol_encode(fmt, name, graph),
    decodeSol: (bytes) => runtimeWasm.sol_decode(bytes),
    decodeSolExt: (bytes, cb) => runtimeWasm.sol_decode_ext(bytes, cb),
  });
  binary.setObjectCodec(amf);

  let sawDataInputCheck = false;
  let mutationBlocked = false;

  class ExtPoint {
    constructor(x = 0, label = '') {
      this.x = x;
      this.label = label;
      Object.defineProperty(this, AmfMod.externalizableBrand, { value: true });
    }
    writeExternal(out) {
      out.writeInt(this.x);
      out.writeUTF(this.label);
    }
    readExternal(inp) {
      sawDataInputCheck = binary.IDataInput.__nfIs(inp) && inp instanceof binary.IDataInput;
      try {
        inp.writeByte(0x7f);
      } catch (_) {
        mutationBlocked = true;
      }
      this.x = inp.readInt();
      this.label = inp.readUTF();
    }
  }
  amf.registerClassAlias('pkg.ExtPoint', ExtPoint);

  const encoded = amf.encode({ first: new ExtPoint(42, 'zero-copy'), second: new ExtPoint(-99, 'amf3') }, 3);
  const solBytes = amf.encodeSol('ext_sol', { item: new ExtPoint(777, 'sol-ext') }, 3);

  // Now occupy the single allowed ByteArray slot (`maxArrays: 1`) BEFORE decoding!
  // If `makeExtReader` tried `binary.fromBytes(...)`, it would throw `ByteArray publication instance limit exceeded`!
  const occupiedSlot = new binary.ByteArray();
  assert.equal(occupiedSlot.length, 0);

  const decoded = amf.decode(encoded, 3);
  assert.equal(sawDataInputCheck, true, 'Scoped input passes IDataInput.__nfIs and instanceof IDataInput');
  assert.equal(mutationBlocked, true, 'Scoped input rejects mutating writes');
  assert.equal(decoded.value.first.x, 42);
  assert.equal(decoded.value.first.label, 'zero-copy');
  assert.equal(decoded.value.second.x, -99);
  assert.equal(decoded.value.second.label, 'amf3');

  // Also verify SOL decodeSolExt zero-copy path while ByteArray budget is still 100% full!
  sawDataInputCheck = false;
  const solDecoded = amf.decodeSol(solBytes);
  assert.equal(sawDataInputCheck, true, 'SOL readExternal receives registered IDataInput');
  assert.equal(solDecoded.data.item.x, 777);
  assert.equal(solDecoded.data.item.label, 'sol-ext');

  binary.dispose();
});

// ---------------------------------------------------------------------------
// 14. RT-18 & RT-28: AVM1 0x09 ActionStopSounds in mounted SWF & discard_provisional_display
// ---------------------------------------------------------------------------
test('RT-18 & RT-28: mounted AVM1 SWF 0x09 ActionStopSounds stops sounds and __nfDiscardProvisional retires only unattached display allocations', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();

  const proj = makeSimpleProject({ name: 'SwfStopAndProvisional', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(proj));
  let stopAllCount = 0;
  const origStopAll = player.stop_all_sounds.bind(player);
  player.stop_all_sounds = (...a) => {
    stopAllCount++;
    return origStopAll(...a);
  };
  const { host } = createRuntimeHost(root, player, [], {
    project: proj,
    bundle: { project: proj },
  });

  try {
    host.dispatchScripts();
    // Part A (RT-28): Provisional unattached Sprite vs attached Sprite
    const SpriteCtor = host.display().builtins['flash.display.Sprite'];
    assert.equal(typeof SpriteCtor.__nfDiscardProvisional, 'function');

    const detached = SpriteCtor.__nfAllocate({});
    assert.equal(host.display().alive(detached), true);
    assert.equal(SpriteCtor.__nfDiscardProvisional(detached), true, 'Unattached provisional Sprite is retired');
    assert.equal(host.display().alive(detached), false, 'Discarded provisional Sprite is no longer alive');

    const attached = SpriteCtor.__nfAllocate({});
    host.proxyFor([]).addChild(attached);
    assert.equal(SpriteCtor.__nfDiscardProvisional(attached), false, 'Attached Sprite must NOT be discarded');
    assert.equal(host.display().alive(attached), true);

    // Part B (RT-18): Build minimal FWS v8 SWF with DoAction (tag 12, len 2 -> 0x0302 LE = [0x02, 0x03]) [0x09 ActionStopSounds, 0x00 End]
    const doActionTag = Buffer.from([0x02, 0x03, 0x09, 0x00]);
    const showFrameTag = Buffer.from([0x40, 0x00]);
    const endTag = Buffer.from([0x00, 0x00]);
    const body = Buffer.concat([Buffer.from([0x00, 0x00, 24, 0x01, 0x00]), doActionTag, showFrameTag, endTag]);
    const swfHeader = Buffer.alloc(8);
    swfHeader.write('FWS', 0);
    swfHeader[3] = 8;
    swfHeader.writeUInt32LE(8 + body.length, 4);
    const swfBytes = new Uint8Array(Buffer.concat([swfHeader, body]));

    const Loader = host.loader().Loader;
    const ByteArray = host.binary().ByteArray;
    const ldr = new Loader();
    host.proxyFor([]).addChild(ldr);
    const ba = new ByteArray();
    for (const b of swfBytes) ba.writeByte(b);
    ba.position = 0;
    ldr.loadBytes(ba);
    await new Promise((r) => setTimeout(r, 20));
    host.dispatchScripts();
    assert.ok(stopAllCount >= 1, 'AVM1 0x09 ActionStopSounds invoked stopAllSounds()');
  } finally {
    host.disposeFamily();
    player.free();
  }
});

// ---------------------------------------------------------------------------
// 15. RT-54 & RT-55: HTTP verbs + AIR scheme scoping + URLStream + FileReference browser/net integration
// ---------------------------------------------------------------------------
test('RT-54 & RT-55: URLLoader & URLStream route HTTP verbs through fetch with close() abort, AIR keeps VFS schemes isolated, and FileReference uses real DOM picker & URLLoader', async () => {
  const { runtimeWasm } = await loadRustHostModules();
  const AirMod = require('../air.js');
  const As3NetSysMod = require('../as3-net-sys.js');

  const binary = ByteArrayMod.create({ wasm: runtimeWasm });
  const eventFamilies = Events.createFamilies(runtimeWasm, {
    isByteArray: (v) => binary.ByteArray.__nfIs(v),
    requestRender: () => {},
  });
  const events = { ...Events, ...eventFamilies };

  const seenFetch = [];
  let pendingAbortResolve = null;
  const net = NetMod.create({
    wasm: runtimeWasm,
    events,
    binary,
    resources: [
      { id: 'r1', path: 'docs/readme.txt', media_type: 'text/plain', data_base64: Buffer.from('Bundled Readme').toString('base64') },
    ],
    fetch: async (url, init) => {
      seenFetch.push({ url, method: init.method, signal: init.signal, body: init.body });
      if (url.includes('/slow-stream')) {
        return await new Promise((resolve, reject) => {
          init.signal?.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')));
          pendingAbortResolve = resolve;
        });
      }
      const respText = `${init.method}:${url}`;
      return {
        ok: true,
        status: 200,
        url,
        headers: new Map([['content-length', String(respText.length)]]),
        arrayBuffer: async () => (init.method === 'HEAD' ? new ArrayBuffer(0) : new TextEncoder().encode(respText).buffer),
      };
    },
  });

  const air = AirMod.create({ wasm: runtimeWasm, events, eventFamilies, binary, net });
  const builtins = {};
  for (const name of ['URLRequest', 'URLRequestHeader', 'URLRequestMethod', 'URLVariables', 'URLLoader', 'URLLoaderDataFormat']) {
    builtins['flash.net.' + name] = net[name];
  }
  for (const name of ['ProgressEvent', 'IOErrorEvent', 'HTTPStatusEvent']) {
    builtins['flash.events.' + name] = net[name];
  }
  for (const [k, v] of Object.entries(air.builtins)) {
    if (!(k in builtins)) builtins[k] = v;
  }
  const netSys = As3NetSysMod.create({ wasm: runtimeWasm, events, binary, net, getAir: () => air, getBuiltins: () => builtins });
  for (const [k, v] of Object.entries(netSys.builtins)) {
    builtins[k] = v;
  }
  // RT-55 ordering: augmentBuiltins runs AFTER as3NetSysHost so FileReference keeps AIR members!
  air.augmentBuiltins(builtins);

  const FR = builtins['flash.net.FileReference'];
  assert.equal(FR.permissionStatus, 'granted', 'AIR FileReference.permissionStatus preserved after augmentBuiltins');
  assert.equal(typeof FR.prototype.uploadUnencoded, 'function', 'AIR FileReference.uploadUnencoded preserved');
  assert.ok(Object.getOwnPropertyDescriptor(FR.prototype, 'extension'), 'AIR FileReference.extension getter preserved');

  // RT-54a: HTTP PUT, DELETE, HEAD, OPTIONS go through real fetch (NOT swallowed by air.js!)
  for (const verb of ['PUT', 'DELETE', 'HEAD', 'OPTIONS']) {
    const req = new net.URLRequest(`https://api.example.test/item?v=${verb}`);
    req.method = net.URLRequestMethod[verb];
    if (verb === 'PUT') req.data = 'updated=1';
    const loader = new net.URLLoader();
    const done = new Promise((resolve, reject) => {
      loader.addEventListener('complete', () => resolve(loader.data));
      loader.addEventListener('ioError', (e) => reject(new Error(e.text)));
    });
    loader.load(req);
    const data = await done;
    if (verb === 'HEAD') {
      assert.equal(data, '');
      assert.ok(loader.bytesTotal > 0, 'HEAD preserves Content-Length bytesTotal');
    } else {
      assert.equal(data, `${verb}:https://api.example.test/item?v=${verb}`);
    }
  }
  assert.equal(seenFetch.length, 4, 'All 4 HTTP verbs reached fetchTransport');

  // RT-54b: AIR URLStream.load on HTTP fetches real payload (never echoes URL string!) and close() aborts!
  const AirURLStream = air.builtins['flash.net.URLStream'];
  const s1 = new AirURLStream();
  const s1Done = new Promise((resolve, reject) => {
    s1.addEventListener('complete', resolve);
    s1.addEventListener('ioError', (e) => reject(new Error(e.text)));
  });
  s1.load(new net.URLRequest('https://api.example.test/stream-payload'));
  await s1Done;
  assert.equal(s1.readUTFBytes(s1.bytesAvailable), 'GET:https://api.example.test/stream-payload');
  s1.close();

  const sAbort = new AirURLStream();
  let abortCompleted = false;
  sAbort.addEventListener('complete', () => { abortCompleted = true; });
  sAbort.load(new net.URLRequest('https://api.example.test/slow-stream'));
  await new Promise((r) => setTimeout(r, 10));
  const slowFetchEntry = seenFetch.find((f) => f.url.includes('/slow-stream'));
  assert.ok(slowFetchEntry, 'Slow URLStream fetch started');
  sAbort.close();
  assert.equal(slowFetchEntry.signal.aborted, true, 'URLStream.close() aborts in-flight fetch');
  pendingAbortResolve?.();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(abortCompleted, false, 'Aborted URLStream never dispatches complete');

  // RT-55b: FileReference with mockBrowseSelection === null uses real DOM <input type="file"> + URLLoader upload/download
  const prevDoc = globalThis.document;
  let lastCreatedInput = null;
  globalThis.document = {
    createElement(tag) {
      const el = makeFakeElement(tag);
      if (tag === 'input') lastCreatedInput = el;
      return el;
    },
  };
  try {
    netSys.setMockBrowseSelection(null);
    const fr = new FR();
    let selectedCount = 0;
    let cancelledCount = 0;
    fr.addEventListener('select', () => selectedCount++);
    fr.addEventListener('cancel', () => cancelledCount++);

    assert.equal(fr.browse(), true);
    assert.ok(lastCreatedInput, 'Real <input type="file"> created');
    assert.equal(selectedCount, 0, 'Does NOT fabricate document.txt synchronously before user picks file');

    // Simulate user cancelling file picker
    lastCreatedInput.dispatchEvent({ type: 'cancel' });
    assert.equal(cancelledCount, 1, 'Picker cancel dispatches cancel event');

    // Browse again and pick a real File-like object with async arrayBuffer()
    assert.equal(fr.browse(), true);
    const realFileBytes = new TextEncoder().encode('Real Browser Picked File');
    lastCreatedInput.files = [
      {
        name: 'picked.txt',
        size: realFileBytes.byteLength,
        lastModified: 1765000000000,
        arrayBuffer: async () => realFileBytes.buffer.slice(0),
      },
    ];
    lastCreatedInput.dispatchEvent({ type: 'change' });
    assert.equal(selectedCount, 1);
    assert.equal(fr.name, 'picked.txt');
    assert.equal(fr.extension, 'txt');

    // Async load() from File.arrayBuffer()
    const loadedPromise = new Promise((resolve) => fr.addEventListener('complete', resolve));
    fr.load();
    await loadedPromise;
    assert.equal(fr.data.readUTFBytes(fr.data.length), 'Real Browser Picked File');

    // Real multipart POST upload via URLLoader
    const uploadDataPromise = new Promise((resolve) => fr.addEventListener('uploadCompleteData', (ev) => resolve(ev.data)));
    fr.upload(new net.URLRequest('https://api.example.test/upload-endpoint'), 'Filedata');
    const serverReply = await uploadDataPromise;
    assert.equal(serverReply, 'POST:https://api.example.test/upload-endpoint');

    // Real binary download via URLLoader (fetches actual HTTP/bundled payload, never `downloaded:...`)
    const dl = new FR();
    const dlDone = new Promise((resolve) => dl.addEventListener('complete', resolve));
    dl.download(new net.URLRequest('https://api.example.test/dl.bin'), 'saved.bin');
    await dlDone;
    assert.equal(dl.data.readUTFBytes(dl.data.length), 'GET:https://api.example.test/dl.bin');
  } finally {
    globalThis.document = prevDoc;
    netSys.dispose();
    air.dispose();
    net.dispose();
    binary.dispose();
  }
});

// ---------------------------------------------------------------------------
// 16. RT-80 & RT-85: Video cue_point_triggered + loop-wrap ordering & Web Audio MP3 PCM extraction
// ---------------------------------------------------------------------------
test('RT-80 & RT-85: VideoHost dispatches timeline cue_point_triggered and loop-wrap cues in order, and AudioHost extracts real Web Audio decoded MP3 PCM', async () => {
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();
  const AudioMod = require('../audio.js');

  // Part A (RT-80): Timeline `cue_point_triggered` + loop-wrap cue ordering
  const vidProj = makeSimpleProject({
    name: 'VideoCuePoints',
    frameCount: 2,
    elements: [
      {
        id: 'vid_el',
        name: 'stageVid',
        transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, alpha: 1 },
        kind: { type: 'video', width: 160, height: 120 },
        scripts: [],
      },
    ],
    resources: [
      { id: 'vid_res', path: 'clip.mp4', media_type: 'video/mp4', data_base64: 'AAAAIGZ0eXBpc29t' },
    ],
  });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(vidProj));
  const { host } = createRuntimeHost(root, player, [], { project: vidProj, bundle: { project: vidProj } });
  try {
    host.dispatchScripts();
    const stageVid = host.proxyFor(['vid_el']);
    const receivedCues = [];
    stageVid.onCuePoint = (info) => receivedCues.push({ via: 'callback', ...info });
    stageVid.addEventListener('cuePoint', (ev) => receivedCues.push({ via: 'event', ...ev.info }));

    host.video().timeline([
      {
        op: 'cue_point_triggered',
        layer_id: 'layer_0',
        resource: 'vid_res',
        frame: 1,
        cue_point: {
          name: 'beat_1',
          time_ms: 250,
          kind: 'action_script',
          parameters: [['section', 'chorus']],
        },
      },
    ]);
    assert.equal(receivedCues.length, 2, 'Both onCuePoint callback and cuePoint event fired');
    assert.equal(receivedCues[0].name, 'beat_1');
    assert.equal(receivedCues[0].time, 0.25);
    assert.equal(receivedCues[0].type, 'actionscript');
    assert.deepEqual(receivedCues[0].parameters, { section: 'chorus' });

    // Verify loop-wrap cue ordering on NetStream (`0.85 -> 0.15` on a `1.0s` looping stream)
    let fakeMedia = null;
    const loopVidHost = VideoMod.create({
      player,
      wasm: runtimeWasm,
      events: Events,
      net: host.net(),
      createVideo() {
        const listeners = new Map();
        fakeMedia = {
          readyState: 4,
          videoWidth: 160,
          videoHeight: 120,
          duration: 1.0,
          currentTime: 0,
          muted: true,
          volume: 0,
          loop: true,
          addEventListener(t, fn) {
            if (!listeners.has(t)) listeners.set(t, []);
            listeners.get(t).push(fn);
          },
          removeEventListener() {},
          play() { return Promise.resolve(); },
          pause() {},
          load() {},
          removeAttribute() {},
          emit(t) { for (const fn of listeners.get(t) || []) fn(); },
        };
        return fakeMedia;
      },
      createObjectURL: () => 'blob:fake-loop-video',
      revokeObjectURL: () => {},
    });
    const nc = new loopVidHost.NetConnection();
    nc.connect(null);
    const ns = new loopVidHost.NetStream(nc);
    const loopCues = [];
    ns.client = { onCuePoint: (c) => loopCues.push(c.name) };
    ns.play('clip.mp4');
    await new Promise((r) => setTimeout(r, 15));
    const streamRec = [...loopVidHost._as3Hook.streamRecords][0];
    streamRec.timelineLoop = true;
    streamRec.duration = 1.0;
    streamRec.cuePoints = [
      { name: 'cue_start', time: 0.1, type: 'event' },
      { name: 'cue_mid', time: 0.5, type: 'event' },
      { name: 'cue_end', time: 0.9, type: 'event' },
    ];
    fakeMedia.emit('loadedmetadata');
    fakeMedia.currentTime = 0.2;
    fakeMedia.emit('timeupdate'); // crosses 0.1 -> ['cue_start']
    fakeMedia.currentTime = 0.85;
    fakeMedia.emit('timeupdate'); // crosses 0.5 -> ['cue_start', 'cue_mid']
    // Loop wrap from 0.85 -> 0.15: MUST fire 'cue_end' (0.9) THEN 'cue_start' (0.1), NOT skip them!
    fakeMedia.currentTime = 0.15;
    fakeMedia.emit('timeupdate');
    assert.deepEqual(loopCues, ['cue_start', 'cue_mid', 'cue_end', 'cue_start']);
    loopVidHost.dispose();
  } finally {
    host.disposeFamily();
    player.free();
  }

  // Part B (RT-85): MP3 Sound.load AND loadCompressedDataFromByteArray use real Web Audio getChannelData PCM
  const mp3Path = path.resolve(root, 'examples/video-and-audio/sound-playback.nflash');
  let mp3Bytes = null;
  if (fs.existsSync(mp3Path)) {
    const rawNflash = JSON.parse(fs.readFileSync(mp3Path, 'utf8'));
    const mp3Res = rawNflash.resources?.find((r) => r.media_type === 'audio/mpeg');
    if (mp3Res) mp3Bytes = Uint8Array.from(Buffer.from(mp3Res.data_base64, 'base64'));
  }
  assert.ok(mp3Bytes && mp3Bytes.byteLength > 100, 'Loaded real MP3 test fixture bytes');

  const binary = ByteArrayMod.create({ wasm: runtimeWasm });
  const eventFamilies = Events.createFamilies(runtimeWasm, {
    isByteArray: (v) => binary.ByteArray.__nfIs(v),
    requestRender: () => {},
  });
  const events = { ...Events, ...eventFamilies };
  const net = NetMod.create({
    wasm: runtimeWasm,
    events,
    binary,
    resources: [
      { id: 'mp3_1', path: 'tone.mp3', media_type: 'audio/mpeg', data_base64: Buffer.from(mp3Bytes).toString('base64') },
    ],
  });

  const ch0 = new Float32Array(2205).fill(0.375);
  const ch1 = new Float32Array(2205).fill(-0.125);
  const audioHost = AudioMod.create({
    wasm: runtimeWasm,
    events,
    net,
    binary,
    createContext() {
      return {
        state: 'running',
        sampleRate: 22050,
        currentTime: 0,
        destination: {},
        resume: () => Promise.resolve(),
        close: () => Promise.resolve(),
        createGain: () => ({ gain: { value: 0 }, connect() {}, disconnect() {} }),
        createStereoPanner: () => ({ pan: { value: 0 }, connect() {}, disconnect() {} }),
        createBufferSource: () => ({ connect() {}, disconnect() {}, start() {}, stop() {} }),
        decodeAudioData: async () => ({
          numberOfChannels: 2,
          sampleRate: 22050,
          length: 2205,
          duration: 0.1,
          getChannelData: (c) => (c === 1 ? ch1 : ch0),
        }),
      };
    },
  });

  try {
    // 1. Sound.load(MP3) -> Sound.extract returns exact Web Audio decoded samples (0.375 / -0.125), NOT sine wave!
    const sLoad = new audioHost.Sound();
    const loadDone = new Promise((resolve, reject) => {
      sLoad.addEventListener('complete', resolve);
      sLoad.addEventListener('ioError', (e) => reject(new Error(e.text)));
    });
    sLoad.load(new net.URLRequest('tone.mp3'));
    await loadDone;
    const out1 = new binary.ByteArray();
    const extracted1 = sLoad.extract(out1, 8, 0);
    assert.equal(extracted1, 8);
    out1.position = 0;
    assert.ok(Math.abs(out1.readFloat() - 0.375) < 1e-5, 'Sound.load extract left channel comes from real AudioBuffer');
    assert.ok(Math.abs(out1.readFloat() + 0.125) < 1e-5, 'Sound.load extract right channel comes from real AudioBuffer');

    // 2. Sound.loadCompressedDataFromByteArray(MP3) -> updates to real Web Audio decoded samples!
    const mp3Ba = binary.fromBytes(mp3Bytes);
    mp3Ba.position = 0;
    const sComp = new audioHost.Sound();
    sComp.loadCompressedDataFromByteArray(mp3Ba, mp3Bytes.byteLength);
    await new Promise((r) => setTimeout(r, 10));
    const out2 = new binary.ByteArray();
    const extracted2 = sComp.extract(out2, 8, 0);
    assert.equal(extracted2, 8);
    out2.position = 0;
    assert.ok(Math.abs(out2.readFloat() - 0.375) < 1e-5, 'loadCompressedDataFromByteArray extract left channel uses real AudioBuffer');
    assert.ok(Math.abs(out2.readFloat() + 0.125) < 1e-5, 'loadCompressedDataFromByteArray extract right channel uses real AudioBuffer');
  } finally {
    audioHost.dispose();
    net.dispose();
    binary.dispose();
  }
});

test('T-551: DisplayObject.transform setter, ByteArray self-readBytes & ownKeys, and cross-language Loader as-intrinsics hydration', async () => {
  // 1. ByteArray.readBytes(self, ...) and indexed enumeration (Object.keys / for..in)
  const binary = ByteArrayMod.create();
  try {
    const ba = new binary.ByteArray();
    for (const b of [10, 20, 30, 40]) ba.writeByte(b);
    ba.foo = 'bar';
    assert.deepEqual(Object.keys(ba), ['0', '1', '2', '3', 'foo']);
    ba.position = 1;
    ba.readBytes(ba, 2, 3);
    assert.equal(ba.length, 5);
    assert.equal(ba.position, 4);
    assert.deepEqual([ba[0], ba[1], ba[2], ba[3], ba[4]], [10, 20, 20, 30, 40]);
  } finally {
    binary.dispose();
  }

  // 2. DisplayObject.transform setter copies matrix and colorTransform and rejects non-Transform
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();
  const proj = makeSimpleProject({ name: 'TransformSetterProj', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(proj));
  const { host } = createRuntimeHost(root, player, [], {
    project: proj,
    bundle: {
      project: proj,
      program: {
        source_url: 'transform-test.js',
        code: 'return { builtins: __nfBuiltins, type(n){ return __nfBuiltins[n]; }, is(v,n){ return Boolean(__nfBuiltins[n]?.__nfIs?.(v)); } };',
      },
    },
  });
  try {
    const builtins = host.program().builtins;
    const Sprite = builtins['flash.display.Sprite'];
    const Matrix = builtins['flash.geom.Matrix'];
    const ColorTransform = builtins['flash.geom.ColorTransform'];
    const stageRoot = host.proxyFor([]);
    const a = new Sprite();
    const b = new Sprite();
    stageRoot.addChild(a);
    stageRoot.addChild(b);
    a.transform.matrix = new Matrix(2, 0, 0, 3, 15, 25);
    a.transform.colorTransform = new ColorTransform(0.5, 0.25, 1, 0.8, 10, 20, 30, 0);
    b.transform = a.transform;
    assert.equal(b.transform.matrix.a, 2);
    assert.equal(b.transform.matrix.d, 3);
    assert.equal(b.transform.matrix.tx, 15);
    assert.equal(b.transform.matrix.ty, 25);
    assert.equal(b.transform.colorTransform.redMultiplier, 0.5);
    assert.equal(b.transform.colorTransform.redOffset, 10);
    assert.throws(() => {
      b.transform = null;
    }, TypeError);
  } finally {
    host.disposeFamily?.();
    player.free?.();
  }

  // 3. Browser-like VM without `require` or `__neoflashAsIntrinsics` auto-fetches sibling `as-intrinsics.js`
  const loaderSource = fs.readFileSync(path.join(webDir, 'loader.js'), 'utf8');
  const intrinsicsSource = fs.readFileSync(path.join(webDir, 'as-intrinsics.js'), 'utf8');
  const childBundleJs =
    'window.NeoFlashBundle = ' +
    JSON.stringify({
      project: makeSimpleProject({ name: 'AsChild', frameCount: 1 }),
      program: { code: '/*__NF_AS_PRELUDE__*/\nreturn { classes: {} };' },
      scripts: [],
    }) +
    ';';
  const fetchedUrls = [];
  const sandbox = {
    TextDecoder,
    TextEncoder,
    Uint8Array,
    ArrayBuffer,
    Promise,
    URL,
    setTimeout,
    clearTimeout,
    console,
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(loaderSource, sandbox);

  let mountedPrelude = null;
  class FakeURLRequest {
    constructor(u) { this.url = u; }
    static __nfIs(v) { return v instanceof FakeURLRequest; }
  }
  const fakeNet = {
    URLRequest: FakeURLRequest,
    loadBytes(req, hooks) {
      fetchedUrls.push(req.url);
      setTimeout(() => {
        if (req.url === 'sub/child/bundle.js') {
          hooks.onComplete(new TextEncoder().encode(childBundleJs));
        } else if (req.url === 'sub/child/as-intrinsics.js') {
          hooks.onComplete(new TextEncoder().encode(intrinsicsSource));
        } else {
          hooks.onEvent(new Events.IOErrorEvent('ioError', false, false, '404 ' + req.url));
        }
      }, 1);
      return { close() {} };
    },
  };
  const fakeBinary = ByteArrayMod.create();
  try {
    const loaderApi = sandbox.NeoFlashLoader.create({
      player: { pixel_decode: () => '{}' },
      events: Events,
      binary: fakeBinary,
      net: fakeNet,
      schedule: (fn) => queueMicrotask(fn),
      display: {
        alive: () => true,
        descriptor: () => ({ owner: 'movie_clip', authored_path: ['clip'] }),
      },
      proxyForRef: () => ({}),
      referenceOf: () => ({ objectRef: { id: 'mc1', generation: '1' }, key: '{"id":"mc1","generation":"1"}' }),
      mountPublishedBundle(_record, bundleObj) {
        mountedPrelude = bundleObj.as_prelude;
        return { contentRef: { id: 'c1', generation: '1' }, width: 320, height: 240, frameRate: 24, events: [] };
      },
    });
    const fakeClip = {};
    const mcl = new loaderApi.MovieClipLoader();
    await new Promise((resolve, reject) => {
      mcl.addListener({
        onLoadInit: () => resolve(),
        onLoadError: (_t, code) => reject(new Error(String(code))),
      });
      mcl.loadClip('sub/child/bundle.js', fakeClip);
    });
    assert.deepEqual(fetchedUrls, ['sub/child/bundle.js', 'sub/child/as-intrinsics.js']);
    assert.equal(typeof mountedPrelude, 'string');
    assert.ok(mountedPrelude.includes('__nfDefaultNativeTypes'));
  } finally {
    fakeBinary.dispose();
  }
});

test('T-552: ByteArray OOB proxy safety, ExternalInterface eval sink blocking & noopener, scrollRect cache updates, and child Timer/interval teardown', async () => {
  // 1. ByteArray OOB index read/has/ownKeys never throws RangeError or allocates unbounded key arrays.
  const binary = ByteArrayMod.create();
  try {
    const ba = new binary.ByteArray();
    ba.writeByte(0x42);
    assert.equal(ba[0], 0x42);
    assert.equal(ba[20_000_000], undefined, 'Out-of-bounds ByteArray read must return undefined');
    assert.equal(20_000_000 in ba, false, 'Out-of-bounds `in` check must return false');
    assert.equal(Object.getOwnPropertyDescriptor(ba, '20000000'), undefined);
    assert.deepEqual(
      Object.keys(ba).filter((k) => /^\d+$/.test(k)),
      ['0']
    );
  } finally {
    binary.dispose();
  }

  // 2. ExternalInterface.call blocks eval/Function/string-timer sinks and navigate severs window.opener.
  const ExternalMod = require('../external.js');
  let lastOpenedWin = null;
  const fakeHostGlobal = {
    eval: () => 'SHOULD_NEVER_RUN',
    Function,
    setTimeout,
    safeEcho: (x) => `ok:${x}`,
    open(url, target) {
      lastOpenedWin = { url, target, opener: fakeHostGlobal };
      return lastOpenedWin;
    },
  };
  fakeHostGlobal.aliasEval = fakeHostGlobal.eval;
  fakeHostGlobal.window = fakeHostGlobal;
  const ext = ExternalMod.create({ hostObject: makeFakeElement('canvas'), hostGlobal: fakeHostGlobal });
  ext.ExternalInterface.marshallExceptions = true;
  try {
    assert.equal(ext.ExternalInterface.call('safeEcho', 'ping'), 'ok:ping');
    assert.throws(() => ext.ExternalInterface.call('eval', '1+1'));
    assert.throws(() => ext.ExternalInterface.call('window.eval', '1+1'));
    assert.throws(() => ext.ExternalInterface.call('aliasEval', '1+1'), /rejects dynamic code evaluation/);
    assert.throws(() => ext.ExternalInterface.call('Function', 'return 1'));
    assert.throws(
      () => ext.ExternalInterface.call('setTimeout', 'alert(1)', 0),
      /rejects dynamic code evaluation/
    );
    ext.navigate({ url: 'https://example.com/docs', method: 'GET' }, '_blank');
    assert.ok(lastOpenedWin, 'window.open must be called cleanly with 2 arguments');
    assert.equal(lastOpenedWin.opener, null, 'opened window must have opener severed to null');
  } finally {
    ext.dispose();
  }

  // 3. Display `updateNodeTransformInCache` preserves `scrollRect` content_local_matrix offset on `.x` change.
  const { runtimeWasm, createRuntimeHost } = await loadRustHostModules();
  const srProj = makeSimpleProject({ name: 'ScrollRectCacheProj', frameCount: 1 });
  const player = new runtimeWasm.WebPlayer(JSON.stringify(srProj));
  const { host } = createRuntimeHost(root, player, [], {
    project: srProj,
    bundle: {
      project: srProj,
      program: {
        source_url: 'sr-test.js',
        code: 'return { builtins: __nfBuiltins, type(n){ return __nfBuiltins[n]; }, is(v,n){ return Boolean(__nfBuiltins[n]?.__nfIs?.(v)); } };',
      },
    },
  });
  try {
    const builtins = host.program().builtins;
    const Sprite = builtins['flash.display.Sprite'];
    const Rectangle = builtins['flash.geom.Rectangle'];
    const Point = builtins['flash.geom.Point'];
    const rootClip = host.proxyFor([]);
    const sp = new Sprite();
    const child = new Sprite();
    sp.addChild(child);
    sp.x = 10;
    sp.y = 20;
    sp.scrollRect = new Rectangle(15, 25, 50, 40);
    rootClip.addChild(sp);

    // Seed scene cache (`10 - 15 = -5`, `20 - 25 = -5`), then mutate `sp.x = 30` (triggering `updateNodeTransformInCache`).
    const ptBefore = child.localToGlobal(new Point(0, 0));
    assert.equal(ptBefore.x, -5);
    assert.equal(ptBefore.y, -5);

    sp.x = 30;
    const ptAfter = child.localToGlobal(new Point(0, 0));
    // With x=30 and scrollRect.x=15, child global origin must be (15, -5), not (30, 20)!
    assert.equal(ptAfter.x, 15, 'scrollRect x offset must survive cached .x update');
    assert.equal(ptAfter.y, -5, 'scrollRect y offset must survive cached .x update');
  } finally {
    host.disposeFamily?.();
    player.free?.();
  }

  // 4. Child `Loader` mount tracks child-constructed `Timer` & `setInterval` and stops them on `loader.unload()`.
  const parentProj = makeSimpleProject({ name: 'ParentTimerHost', frameCount: 1 });
  const childProj = makeSimpleProject({
    name: 'ChildWithTimer',
    frameCount: 1,
    scripts: [{ frame: 0, source: 'startTimer();' }],
  });
  let childTicks = 0;
  const childBundle = {
    neoflash_format: 'published-bundle-v1',
    project: childProj,
    program: {
      code: `return {
        builtins: __nfBuiltins,
        type(n) { return __nfBuiltins[n]; },
      };`,
    },
    scripts: [
      {
        language: 'action_script3',
        source: 'startTimer();',
        location: 'child:frame0',
        code: `
          const Timer = __nfProgram.type('flash.utils.Timer');
          const setInt = __nfProgram.type('flash.utils.setInterval');
          const t = new Timer(5, 0);
          t.addEventListener('timer', () => { trace('CHILD_TICK'); });
          t.start();
          setInt(() => { trace('CHILD_INTERVAL'); }, 5);
        `,
      },
    ],
  };
  const p2 = new runtimeWasm.WebPlayer(JSON.stringify(parentProj));
  const { host: h2, traceCalls: traces2 } = createRuntimeHost(root, p2, [], {
    project: parentProj,
    bundle: {
      project: parentProj,
      program: { code: 'return { type(n) { return __nfBuiltins[n]; } };' },
    },
    net: {
      fetch: async () => {
        const txt = JSON.stringify(childBundle);
        return { ok: true, status: 200, text: async () => txt, arrayBuffer: async () => Buffer.from(txt, 'utf8') };
      },
    },
  });
  try {
    const prog2 = h2.program();
    const Loader = prog2.type('flash.display.Loader');
    const URLRequest = prog2.type('flash.net.URLRequest');
    const root2 = h2.proxyFor([]);
    const loader = new Loader();
    root2.addChild(loader);
    loader.load(new URLRequest('http://example.test/child-timer/bundle.json'));
    await new Promise((r) => setTimeout(r, 35));
    childTicks = traces2.length;
    assert.ok(childTicks >= 2, `Child timer/interval should fire while mounted, got ${childTicks}`);

    loader.unload();
    const afterUnloadCount = traces2.length;
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(
      traces2.length,
      afterUnloadCount,
      'Unloading child bundle must stop child-created Timer and setInterval handles'
    );
  } finally {
    h2.disposeFamily();
    p2.free();
  }
});
