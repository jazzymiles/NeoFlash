// End-to-end verification of raw .swf (`FWS`, `CWS`, `ZWS`) decoding, timeline playback,
// shape/sprite/text Stage rendering, bounded AVM1/AVM2 frame action execution, and
// unload/unloadAndStop lifecycle in `Loader.load` and `Loader.loadBytes`.
const assert = require('node:assert/strict');
const test = require('node:test');
const zlib = require('node:zlib');
const { resolve } = require('node:path');

const root = resolve(__dirname, '../..');

class BitWriter {
  constructor() {
    this.bytes = [];
    this.cur = 0;
    this.used = 0;
  }
  writeUBits(val, n) {
    for (let i = n - 1; i >= 0; i--) {
      const bit = (val >>> i) & 1;
      this.cur = (this.cur << 1) | bit;
      this.used++;
      if (this.used === 8) {
        this.bytes.push(this.cur & 0xff);
        this.cur = 0;
        this.used = 0;
      }
    }
  }
  writeSBits(val, n) {
    const mask = n >= 32 ? 0xffffffff : ((1 << n) - 1);
    this.writeUBits(val & mask, n);
  }
  align() {
    if (this.used > 0) {
      this.bytes.push((this.cur << (8 - this.used)) & 0xff);
      this.cur = 0;
      this.used = 0;
    }
  }
  writeU8(v) {
    this.align();
    this.bytes.push(v & 0xff);
  }
  writeU16(v) {
    this.writeU8(v & 0xff);
    this.writeU8((v >>> 8) & 0xff);
  }
  writeU32(v) {
    this.writeU16(v & 0xffff);
    this.writeU16((v >>> 16) & 0xffff);
  }
  writeBytes(arr) {
    this.align();
    for (const b of arr) this.bytes.push(b & 0xff);
  }
  writeCString(str) {
    this.writeBytes(Buffer.from(str, 'utf8'));
    this.writeU8(0);
  }
  writeRect(xmin, xmax, ymin, ymax) {
    this.align();
    const nbits = 15;
    this.writeUBits(nbits, 5);
    this.writeSBits(xmin, nbits);
    this.writeSBits(xmax, nbits);
    this.writeSBits(ymin, nbits);
    this.writeSBits(ymax, nbits);
    this.align();
  }
  writeTranslateMatrix(txTwips, tyTwips) {
    this.align();
    this.writeUBits(0, 1); // hasScale = 0
    this.writeUBits(0, 1); // hasRotate = 0
    const nbits = 14;
    this.writeUBits(nbits, 5);
    this.writeSBits(txTwips, nbits);
    this.writeSBits(tyTwips, nbits);
    this.align();
  }
  toBuffer() {
    this.align();
    return Buffer.from(this.bytes);
  }
}

function makeSwfTag(code, payloadBuf) {
  const payload = Buffer.from(payloadBuf);
  if (payload.length < 0x3f) {
    const hdr = Buffer.alloc(2);
    hdr.writeUInt16LE((code << 6) | payload.length, 0);
    return Buffer.concat([hdr, payload]);
  }
  const hdr = Buffer.alloc(6);
  hdr.writeUInt16LE((code << 6) | 0x3f, 0);
  hdr.writeUInt32LE(payload.length, 2);
  return Buffer.concat([hdr, payload]);
}

function makeSolidRectShapeTag(charId, wPx, hPx, rgb) {
  const w = wPx * 20;
  const h = hPx * 20;
  const bw = new BitWriter();
  bw.writeU16(charId);
  bw.writeRect(0, w, 0, h);
  bw.writeU8(1); // 1 fill style
  bw.writeU8(0x00); // solid fill
  bw.writeU8((rgb >>> 16) & 0xff);
  bw.writeU8((rgb >>> 8) & 0xff);
  bw.writeU8(rgb & 0xff);
  bw.writeU8(0); // 0 line styles
  bw.writeUBits(1, 4); // numFillBits = 1
  bw.writeUBits(0, 4); // numLineBits = 0

  // StyleChangeRecord: moveTo(0,0) + fillStyle1 = 1
  bw.writeUBits(0, 1); // non-edge
  bw.writeUBits(0, 1); // stateNewStyles
  bw.writeUBits(0, 1); // stateLineStyle
  bw.writeUBits(1, 1); // stateFillStyle1
  bw.writeUBits(0, 1); // stateFillStyle0
  bw.writeUBits(1, 1); // stateMoveTo
  bw.writeUBits(1, 5); // moveBits = 1
  bw.writeSBits(0, 1);
  bw.writeSBits(0, 1);
  bw.writeUBits(1, 1); // fillStyle1 = 1

  const writeLine = (dx, dy) => {
    bw.writeUBits(1, 1); // edge
    bw.writeUBits(1, 1); // straight
    const nbits = 13; // numBits - 2 => 15 bits
    bw.writeUBits(nbits, 4);
    bw.writeUBits(1, 1); // general line
    bw.writeSBits(dx, nbits + 2);
    bw.writeSBits(dy, nbits + 2);
  };
  writeLine(w, 0);
  writeLine(0, h);
  writeLine(-w, 0);
  writeLine(0, -h);

  // EndShapeRecord
  bw.writeUBits(0, 6);
  return makeSwfTag(2, bw.toBuffer()); // DefineShape (tag 2)
}

function makePlaceObject2({ depth, charId = null, move = false, txPx = 0, tyPx = 0, name = null }) {
  const bw = new BitWriter();
  let flags = 0;
  if (move) flags |= 0x01;
  if (charId !== null) flags |= 0x02;
  flags |= 0x04; // hasMatrix
  if (name !== null) flags |= 0x20;
  bw.writeU8(flags);
  bw.writeU16(depth);
  if (charId !== null) bw.writeU16(charId);
  bw.writeTranslateMatrix(txPx * 20, tyPx * 20);
  if (name !== null) bw.writeCString(name);
  return makeSwfTag(26, bw.toBuffer());
}

function makeDefineEditTextTag(charId, wPx, hPx, initialText) {
  const bw = new BitWriter();
  bw.writeU16(charId);
  bw.writeRect(0, wPx * 20, 0, hPx * 20);
  // flags1: HasText(0x80) | ReadOnly(0x08) | HasTextColor(0x04) | HasFont(0x02) = 0x8E
  bw.writeU8(0x8e);
  bw.writeU8(0x00);
  bw.writeU16(99); // fontId
  bw.writeU16(14 * 20); // fontHeight
  bw.writeU8(20); bw.writeU8(30); bw.writeU8(40); bw.writeU8(255); // RGBA
  bw.writeCString(''); // variableName
  bw.writeCString(initialText);
  return makeSwfTag(37, bw.toBuffer());
}

function wrapSwf(sig, version, widthPx, heightPx, fps, frameCount, tags, lzmaCompress = null) {
  const hdr = new BitWriter();
  hdr.writeRect(0, widthPx * 20, 0, heightPx * 20);
  hdr.writeU16(Math.round(fps * 256));
  hdr.writeU16(frameCount);
  const endTag = makeSwfTag(0, Buffer.alloc(0));
  const body = Buffer.concat([hdr.toBuffer(), ...tags, endTag]);
  const uncompressedLen = 8 + body.length;

  if (sig === 'FWS') {
    const pre = Buffer.alloc(8);
    pre.write('FWS', 0, 'ascii');
    pre[3] = version;
    pre.writeUInt32LE(uncompressedLen, 4);
    return Buffer.concat([pre, body]);
  }
  if (sig === 'CWS') {
    const pre = Buffer.alloc(8);
    pre.write('CWS', 0, 'ascii');
    pre[3] = version;
    pre.writeUInt32LE(uncompressedLen, 4);
    return Buffer.concat([pre, zlib.deflateSync(body)]);
  }
  if (sig === 'ZWS') {
    // ByteArray.compress("lzma") produces 5-byte props + 8-byte uncompressed size + LZMA data.
    // SWF ZWS header is: 'ZWS' (3) + version (1) + uncompressed_len (4) + compressed_len (4) + props (5) + lzma_data!
    const fullLzma = Buffer.from(lzmaCompress(body));
    const props = fullLzma.subarray(0, 5);
    const lzmaData = fullLzma.subarray(13);
    const pre = Buffer.alloc(12);
    pre.write('ZWS', 0, 'ascii');
    pre[3] = version;
    pre.writeUInt32LE(uncompressedLen, 4);
    pre.writeUInt32LE(lzmaData.length, 8);
    return Buffer.concat([pre, props, lzmaData]);
  }
  throw new Error(`Unknown sig ${sig}`);
}

function writeU30(arr, val) {
  let v = val >>> 0;
  while (v >= 0x80) {
    arr.push((v & 0x7f) | 0x80);
    v >>>= 7;
  }
  arr.push(v & 0x7f);
}

function makeAvm2DoAbc2Tag() {
  // Builds a minimal valid DoABC2 tag with Document Class "MainDoc" whose constructor:
  // - traces "avm2-ctor"
  // - sets this.avm2Count = 7
  // - calls addFrameScript(0, frame1Fn, 1, frame2Fn)
  // frame1Fn: traces "avm2-f1", calls stop()
  // frame2Fn: traces "avm2-f2", sets this.avm2Count = 202
  const abc = [];
  // minor=16, major=46
  abc.push(16, 0, 46, 0);
  // int pool: count=1 (empty)
  writeU30(abc, 1);
  // uint pool: count=1
  writeU30(abc, 1);
  // double pool: count=1
  writeU30(abc, 1);

  const strings = [
    '', // 0
    '', // 1: empty package ns
    'MainDoc', // 2
    'Object', // 3
    'trace', // 4
    'stop', // 5
    'addFrameScript', // 6
    'avm2Count', // 7
    'avm2-ctor', // 8
    'avm2-f1', // 9
    'avm2-f2', // 10
    'valueOf', // 11
    'undefined', // 12
  ];
  writeU30(abc, strings.length);
  for (let i = 1; i < strings.length; i++) {
    const b = Buffer.from(strings[i], 'utf8');
    writeU30(abc, b.length);
    for (const c of b) abc.push(c);
  }

  // namespaces: count=2 => [1]: PackageNamespace(0x16, str 1 "")
  writeU30(abc, 2);
  abc.push(0x16); writeU30(abc, 1);

  // ns_sets: count=1
  writeU30(abc, 1);

  // multinames:
  // 1: QName(ns 1, "MainDoc"=2)
  // 2: QName(ns 1, "Object"=3)
  // 3: QName(ns 1, "trace"=4)
  // 4: QName(ns 1, "stop"=5)
  // 5: QName(ns 1, "addFrameScript"=6)
  // 6: QName(ns 1, "avm2Count"=7)
  const mnStrIds = [2, 3, 4, 5, 6, 7, 12]; // QName 7: undefined
  writeU30(abc, 1 + mnStrIds.length);
  for (const sid of mnStrIds) {
    abc.push(0x07); // QName
    writeU30(abc, 1);
    writeU30(abc, sid);
  }

  // methods: 0 cinit, 1 iinit, 2 script_init, 3 frame1Fn, 4 frame2Fn, 5 valueOf
  writeU30(abc, 6);
  for (let m = 0; m < 6; m++) {
    writeU30(abc, 0); // param_count
    writeU30(abc, 0); // return_type
    writeU30(abc, 0); // name
    abc.push(0); // flags
  }

  // metadata: 0
  writeU30(abc, 0);

  // classes: 1 ("MainDoc")
  writeU30(abc, 1);
  // instance_info[0]
  writeU30(abc, 1); // name = MainDoc (mn 1)
  writeU30(abc, 2); // super = Object (mn 2)
  abc.push(0); // flags (dynamic)
  writeU30(abc, 0); // intrf_count
  writeU30(abc, 1); // iinit = method 1
  writeU30(abc, 0); // trait_count
  // class_info[0]
  writeU30(abc, 0); // cinit = method 0
  writeU30(abc, 0); // trait_count

  // scripts: 1
  writeU30(abc, 1);
  writeU30(abc, 2); // init = method 2
  writeU30(abc, 0); // trait_count

  // bodies: 3 bodies (method 1 = iinit, method 3 = frame1Fn, method 4 = frame2Fn)
  // Method 1 (iinit):
  //   findpropstrict(trace=3), pushstring("avm2-ctor"=8), callpropvoid(trace=3, 1)
  //   getlocal_0, pushbyte(7), setproperty(avm2Count=6)
  //   findpropstrict(addFrameScript=5), pushbyte(0), newfunction(3), pushbyte(1), newfunction(4), callpropvoid(addFrameScript=5, 4)
  //   returnvoid
  const iinitCode = [
    0x5d, 3, 0x2c, 8, 0x4f, 3, 1,
    0xd0, 0x24, 7, 0x61, 6,
    0x5d, 5, 0x24, 0, 0x40, 3, 0x24, 1, 0x40, 4, 0x4f, 5, 4,
    0x47,
  ];
  // Method 3 (frame1Fn):
  //   findpropstrict(trace=3), pushstring("avm2-f1"=9), callpropvoid(trace=3, 1)
  //   findpropstrict(stop=4), callpropvoid(stop=4, 0)
  //   returnvoid
  const f1Code = [
    0x5d, 3, 0x2c, 9, 0x4f, 3, 1,
    0x5d, 4, 0x4f, 4, 0,
  ];
  // Real frame bytecode: Number arithmetic keeps NaN, int operations wrap to 32 bits.
  for (const ops of [
    [0x2c, 11, 0x40, 5, 0x55, 1, 0x24, 2, 0xa0], // ({valueOf: () => 7}) + 2
    [0x2c, 12, 0x24, 5, 0x55, 1, 0x30, 0x60, 7, 0x1d, 0x24, 2, 0xa0], // lexical undefined shadows the global
    [0x21, 0x24, 2, 0xa2],                     // undefined * 2
    [0x24, 1, 0x24, 31, 0xa5, 0xc1],         // decrement_i(int.MIN_VALUE)
    [0x24, 1, 0x24, 30, 0xa5, 0x24, 8, 0xc7], // multiply_i(1 << 30, 8)
    [0x24, 1, 0x24, 31, 0xa5, 0x24, 1, 0xc6], // subtract_i(int.MIN_VALUE, 1)
  ]) {
    f1Code.push(0x5d, 3, ...ops, 0x4f, 3, 1);
  }
  f1Code.push(0x47);
  // Method 4 (frame2Fn):
  //   findpropstrict(trace=3), pushstring("avm2-f2"=10), callpropvoid(trace=3, 1)
  //   getlocal_0, pushshort(202 => u30/s32: 0xCA, 0x01), setproperty(avm2Count=6)
  //   returnvoid
  const f2Code = [
    0x5d, 3, 0x2c, 10, 0x4f, 3, 1,
    0xd0, 0x25, 0xca, 0x01, 0x61, 6,
    0x47,
  ];

  const bodies = [
    [1, iinitCode],
    [3, f1Code],
    [4, f2Code],
    [5, [0x24, 7, 0x48]], // valueOf returns 7
  ];
  writeU30(abc, bodies.length);
  for (const [mid, code] of bodies) {
    writeU30(abc, mid);
    writeU30(abc, 8); // max_stack
    writeU30(abc, 4); // local_count
    writeU30(abc, 0); // init_scope
    writeU30(abc, 4); // max_scope
    writeU30(abc, code.length);
    for (const b of code) abc.push(b);
    writeU30(abc, 0); // exc_count
    writeU30(abc, 0); // trait_count
  }

  // DoABC2 header: flags (4 bytes LE = 1) + name ("frame\0") + abc bytes
  const prefix = Buffer.from([1, 0, 0, 0, ...Buffer.from('frame\0', 'utf8')]);
  return makeSwfTag(82, Buffer.concat([prefix, Buffer.from(abc)]));
}

const avm1PushStr = str => {
  const b = Buffer.from(str + '\0', 'utf8');
  const out = Buffer.alloc(1 + 2 + 1 + b.length);
  out[0] = 0x96; // ActionPush
  out.writeUInt16LE(1 + b.length, 1);
  out[3] = 0; // string type
  b.copy(out, 4);
  return out;
};

test('AVM1 loadMovie resolves nested SWFs from their declaring file and unloads only the requested clip', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const frame = (...actions) => [
    makeSwfTag(12, Buffer.concat([...actions, Buffer.from([0x07, 0])])), // stop, end
    makeSwfTag(1, Buffer.alloc(0)),
  ];
  const getMovie = (url, target) => Buffer.concat([
    avm1PushStr(url), avm1PushStr(target), Buffer.from([0x9a, 1, 0, 0x40]), // GetURL2, LoadTargetFlag
  ]);
  const clip = (message, child, target) => wrapSwf('FWS', 8, 120, 80, 24, 2, [
    makeSwfTag(39, Buffer.from([1, 0, 1, 0, 0x40, 0, 0, 0])),
    makePlaceObject2({ depth: 1, charId: 1, name: 'slot' }),
    ...frame(avm1PushStr(message), Buffer.from([0x26]), ...(child ? [getMovie(child, target)] : [])),
    ...frame(getMovie('', 'slot')),
  ]);
  const files = {
    'chapters/start.swf': clip('first', './sub/next.swf?v=1', '_root.slot'),
    'chapters/sub/next.swf': clip('second', '../last.swf', 'slot'),
    'chapters/last.swf': clip('third'),
    'sub/next.swf': clip('wrong root file'),
  };
  const project = {
    format_version: 3, name: 'SWF chain', width: 320, height: 240, fps: 24,
    background: [255, 255, 255, 255], root: 'root',
    resources: Object.entries(files).map(([path, bytes], i) => ({
      id: 'movie-' + i, path, media_type: 'application/x-shockwave-flash', data_base64: bytes.toString('base64'),
    })),
    symbols: [{ id: 'root', name: 'Main', kind: 'movie_clip', timeline: {
      frame_count: 1, layers: [{ id: 'l0', name: 'L0', visible: true, locked: false,
        keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }], scripts: [],
    }}],
  };
  // The same names can also occur in a nested publish. The redirect
  // index.html -> bundle.js and the second SWF must stay inside its scope.
  const inside = structuredClone(project);
  inside.resources[2].data_base64 = clip('inside').toString('base64');
  inside.symbols[0].timeline.scripts = [
    { frame: 0, script: { language: 'java_script', source: 'start' } },
  ];
  const bundle = (proj, url) => 'globalThis.NeoFlashBundle = ' + JSON.stringify({
    project: proj, scripts: [{
      language: 'java_script', source: 'start', location: 'frame1',
      code: "const m = this.createEmptyMovieClip('embed', 1); m._lockroot=true; m.loadMovie(" + JSON.stringify(url) + ");",
    }],
  }) + ';';
  const outer = structuredClone(inside);
  outer.resources = [
    { id: 'index', path: 'mini/index.html', media_type: 'text/html',
      data_base64: Buffer.from('<!doctype html><html><script src="bundle.js"></script></html>').toString('base64')},
    { id: 'bundle', path: 'mini/bundle.js', media_type: 'text/javascript',
      data_base64: Buffer.from(bundle(inside, 'chapters/start.swf')).toString('base64')},
  ];
  project.resources.push({ id: 'outer', path: 'parent.js', media_type: 'text/javascript',
    data_base64: Buffer.from(bundle(outer, 'mini/index.html')).toString('base64')});
  const player = new runtimeWasm.WebPlayer(JSON.stringify(project));
  const tasks = [];
  const schedule = fn => tasks.push(fn);
  const { host, traceCalls } = createRuntimeHost(root, player, [], {
    project, bundle: { project }, net: { schedule }, loader: { schedule },
  });
  async function flush() {
    for (let i = 0; i < 80; i++) {
      if (tasks.length) tasks.shift()();
      await Promise.resolve();
    }
    assert.equal(tasks.length, 0);
  }
  try {
    const stage = host.proxyFor([]);
    const unrelated = stage.createEmptyMovieClip('slot', 1);
    const holder = stage.createEmptyMovieClip('holder', 2);
    holder._lockroot = true;
    assert.equal(holder._root, holder);
    for (let pass = 0; pass < 2; pass++) {
      traceCalls.length = 0;
      holder.loadMovie('chapters/start.swf');
      await flush();
      assert.deepEqual(traceCalls.map(row => row[0]), ['first', 'second', 'third']);
      assert.equal(unrelated.getBytesLoaded(), 0);
      assert.equal(holder.slot.slot.getBytesLoaded(), files['chapters/last.swf'].length);
      holder.gotoAndStop(2);
      host.dispatchScripts();
      assert.equal(holder.slot.getBytesLoaded(), 0);
      assert.equal(holder.getBytesLoaded(), files['chapters/start.swf'].length);
      holder.unloadMovie();
    }
    traceCalls.length = 0;
    holder._lockroot = false;
    assert.equal(holder._root, stage);
    holder.loadMovie('parent.js');
    await flush();
    assert.deepEqual(traceCalls.map(row => row[0]), ['first', 'second', 'inside']);
    holder.unloadMovie();
    await flush();
    assert.ok(!project.resources.some(r => r.path.startsWith('__nfpub/')));
  } finally {
    host.disposeFamily();
    player.free();
  }
});

test('Loader.loadBytes and Loader.load execute FWS, CWS, and ZWS SWFs with timeline, shapes/sprites/text, AVM1/AVM2 actions, and clean unloadAndStop', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  // Build an AVM1 multi-frame SWF (SWF v8, 120x80, 24 fps, 3 frames):
  // - Shape 1: 30x30 red square
  // - Shape 2: 20x20 blue square inside Sprite 3
  // - EditText 4: "Hello SWF"
  // - Frame 1 ("intro"): Place Shape 1 at (10,10), DoAction: this.avm1State = "f1"; trace("avm1-1"); stop();
  // - Frame 2 ("mid"): Move Shape 1 to (60,10), DoAction: this.avm1State = "f2"; trace("avm1-2");
  // - Frame 3 ("done"): Place Sprite 3 at (10,40) + EditText 4 at (40,40), DoAction: this.avm1State = "f3";
  const doActionF1 = Buffer.concat([
    avm1PushStr('avm1-1'), Buffer.from([0x26]), // trace("avm1-1")
    avm1PushStr('avm1State'), avm1PushStr('f1'), Buffer.from([0x1d]), // SetVariable
    Buffer.from([0x07, 0x00]), // ActionStop + End
  ]);
  const doActionF2 = Buffer.concat([
    avm1PushStr('avm1-2'), Buffer.from([0x26]),
    avm1PushStr('avm1State'), avm1PushStr('f2'), Buffer.from([0x1d]),
    Buffer.from([0x00]),
  ]);
  const doActionF3 = Buffer.concat([
    avm1PushStr('avm1State'), avm1PushStr('f3'), Buffer.from([0x1d]),
    Buffer.from([0x00]),
  ]);

  // DefineSprite (id=3, 1 frame, places Shape 2 at (0,0))
  const spriteSub = Buffer.concat([
    makePlaceObject2({ depth: 1, charId: 2, txPx: 0, tyPx: 0 }),
    makeSwfTag(1, Buffer.alloc(0)),
    makeSwfTag(0, Buffer.alloc(0)),
  ]);
  const spriteHdr = Buffer.alloc(4);
  spriteHdr.writeUInt16LE(3, 0);
  spriteHdr.writeUInt16LE(1, 2);

  const avm1Tags = [
    makeSwfTag(69, Buffer.from([0x00, 0, 0, 0])), // FileAttributes: AS3=0 => actionScriptVersion=2
    makeSolidRectShapeTag(1, 30, 30, 0xff0000),
    makeSolidRectShapeTag(2, 20, 20, 0x0044ff),
    makeSwfTag(39, Buffer.concat([spriteHdr, spriteSub])), // DefineSprite 3
    makeSwfTag(59, Buffer.concat([Buffer.from([3, 0]), avm1PushStr('avm1-init'), Buffer.from([0x26, 0])])),
    makeDefineEditTextTag(4, 70, 24, 'Hello SWF'),
    makeSwfTag(34, Buffer.from([5, 0, 1, 0, 0, 0])), // DefineButton2 with menu tracking
    makePlaceObject2({ depth: 4, charId: 5, txPx: 0, tyPx: 0, name: 'menu' }),
    makeSwfTag(43, Buffer.from('intro\0', 'utf8')),
    makePlaceObject2({ depth: 1, charId: 1, txPx: 10, tyPx: 10, name: 'box' }),
    makeSwfTag(12, doActionF1),
    makeSwfTag(1, Buffer.alloc(0)), // ShowFrame 1
    makeSwfTag(43, Buffer.from('mid\0', 'utf8')),
    makePlaceObject2({ depth: 1, move: true, txPx: 60, tyPx: 10 }),
    makeSwfTag(12, doActionF2),
    makeSwfTag(1, Buffer.alloc(0)), // ShowFrame 2
    makeSwfTag(43, Buffer.from('done\0', 'utf8')),
    makeSwfTag(43, Buffer.from('finish\0\x01', 'utf8')),
    makePlaceObject2({ depth: 2, charId: 3, txPx: 10, tyPx: 40, name: 'nestedSprite' }),
    makePlaceObject2({ depth: 3, charId: 4, txPx: 40, tyPx: 40, name: 'labelField' }),
    makeSwfTag(12, doActionF3),
    makeSwfTag(1, Buffer.alloc(0)), // ShowFrame 3
  ];

  const cwsAvm1 = wrapSwf('CWS', 8, 120, 80, 24, 3, avm1Tags);

  const baseProject = {
    format_version: 3,
    name: 'SWF Loader Host',
    width: 320,
    height: 240,
    fps: 30,
    background: [255, 255, 255, 255],
    root: 'root',
    resources: [
      {
        id: 'res-cws',
        path: 'clips/avm1_anim.swf',
        media_type: 'application/x-shockwave-flash',
        data_base64: cwsAvm1.toString('base64'),
      },
    ],
    symbols: [
      {
        id: 'root',
        name: 'Main',
        kind: 'movie_clip',
        timeline: {
          frame_count: 1,
          layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
          scripts: [],
        },
      },
    ],
  };

  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProject));
  const { host, traceCalls } = createRuntimeHost(root, player, [], {
    project: baseProject,
    bundle: { project: baseProject },
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const MovieClip = prog.type('flash.display.MovieClip');
    const BitmapData = prog.type('flash.display.BitmapData');
    const URLRequest = prog.type('flash.net.URLRequest');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const rootClip = host.proxyFor([]);

    // 1. Test Loader.load(URLRequest) with CWS (zlib) AVM1 multi-frame SWF
    const cwsLoader = new Loader();
    rootClip.addChild(cwsLoader);
    let cwsInit = false, cwsComplete = false, cwsUnloaded = false;
    cwsLoader.contentLoaderInfo.addEventListener('init', () => { cwsInit = true; });
    cwsLoader.contentLoaderInfo.addEventListener('complete', () => { cwsComplete = true; });
    cwsLoader.contentLoaderInfo.addEventListener('unload', () => { cwsUnloaded = true; });

    cwsLoader.load(new URLRequest('clips/avm1_anim.swf'));
    await new Promise(r => setTimeout(r, 25));

    assert.equal(cwsInit, true);
    assert.equal(cwsComplete, true);
    assert.equal(cwsLoader.contentLoaderInfo.contentType, 'application/x-shockwave-flash');
    assert.equal(cwsLoader.contentLoaderInfo.swfVersion, 8);
    assert.equal(cwsLoader.contentLoaderInfo.actionScriptVersion, 2);
    assert.equal(cwsLoader.contentLoaderInfo.frameRate, 24);
    assert.equal(cwsLoader.contentLoaderInfo.width, 120);
    assert.equal(cwsLoader.contentLoaderInfo.height, 80);
    assert.equal(cwsLoader.contentLoaderInfo.bytesLoaded, cwsAvm1.length);
    assert.equal(cwsLoader.contentLoaderInfo.bytesTotal, cwsAvm1.length);

    const mc1 = cwsLoader.content;
    assert.equal(prog.is(mc1, 'flash.display.MovieClip'), true);
    assert.equal(MovieClip.__nfIs?.(mc1) ?? prog.is(mc1, 'flash.display.MovieClip'), true);
    assert.equal(mc1.totalFrames, 3);
    assert.equal(mc1.currentFrame, 1);
    assert.equal(mc1.avm1State, 'f1', 'AVM1 DoAction frame 1 executed');
    assert.equal(mc1.getChildByName('menu').trackAsMenu, true);
    assert.ok(traceCalls.some(row => row[0] === 'avm1-1'));

    // Verify frame 1 Stage rendering: red square at (10..40, 10..40)
    const snap1 = new BitmapData(120, 80, true, 0x00000000);
    snap1.draw(cwsLoader);
    assert.equal(snap1.getPixel32(20, 20) >>> 0, 0xffff0000, 'frame 1 red DefineShape rendered at (20,20)');
    assert.equal(snap1.getPixel32(70, 20) >>> 0, 0x00000000, 'frame 1 empty at (70,20)');

    // Advance via gotoAndStop(2) -> red square moves to (60..90, 10..40) and frame 2 DoAction runs
    mc1.gotoAndStop(2);
    host.dispatchScripts();
    assert.equal(mc1.currentFrame, 2);
    assert.equal(mc1.avm1State, 'f2');
    assert.ok(traceCalls.some(row => row[0] === 'avm1-2'));
    const snap2 = new BitmapData(120, 80, true, 0x00000000);
    snap2.draw(cwsLoader);
    assert.equal(snap2.getPixel32(20, 20) >>> 0, 0x00000000, 'frame 2 moved shape away from (20,20)');
    assert.equal(snap2.getPixel32(70, 20) >>> 0, 0xffff0000, 'frame 2 moved shape to (70,20)');

    // Jump by frame label gotoAndStop("done") -> frame 3 renders nested DefineSprite (blue) + DefineEditText
    mc1.gotoAndStop('finish');
    host.dispatchScripts();
    assert.equal(mc1.currentFrame, 3);
    assert.equal(mc1.avm1State, 'f3');
    assert.ok(mc1.getChildByName('nestedSprite'), 'nested DefineSprite instance present');
    assert.equal(mc1.getChildByName('labelField').text, 'Hello SWF', 'DefineEditText decoded');
    const snap3 = new BitmapData(120, 80, true, 0x00000000);
    snap3.draw(cwsLoader);
    assert.equal(snap3.getPixel32(15, 45) >>> 0, 0xff0044ff, 'nested DefineSprite rendered blue square at (15,45)');

    // Test play() / stop() / gotoAndPlay(1)
    mc1.gotoAndPlay(2);
    assert.equal(mc1.currentFrame, 2);
    mc1.stop();

    mc1.gotoAndStop('intro');
    host.dispatchScripts();
    assert.deepEqual(traceCalls.map(row => row[0]).filter(value => value === 'avm1-init' || value === 'avm1-1'),
      ['avm1-init', 'avm1-1', 'avm1-1'], 'init actions precede ordinary frame actions and run once per load');

    // Unload cleanly via unloadAndStop(true)
    cwsLoader.unloadAndStop(true);
    assert.equal(cwsUnloaded, true);
    assert.equal(cwsLoader.content, null);
    assert.equal(cwsLoader.numChildren, 0);

    // 2. Test Loader.loadBytes(ByteArray) with ZWS (LZMA) AVM2 SWF (v13, DoABC2 + SymbolClass + addFrameScript)
    const symClassPayload = new BitWriter();
    symClassPayload.writeU16(1);
    symClassPayload.writeU16(0); // tag 0 = Document Class
    symClassPayload.writeCString('MainDoc');

    const avm2Tags = [
      makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])), // FileAttributes: AS3=1
      makeSolidRectShapeTag(1, 24, 24, 0x00cc66),
      makePlaceObject2({ depth: 1, charId: 1, txPx: 8, tyPx: 8 }),
      makeAvm2DoAbc2Tag(),
      makeSwfTag(76, symClassPayload.toBuffer()), // SymbolClass
      makeSwfTag(1, Buffer.alloc(0)), // ShowFrame 1
      makePlaceObject2({ depth: 1, move: true, txPx: 48, tyPx: 8 }),
      makeSwfTag(1, Buffer.alloc(0)), // ShowFrame 2
    ];

    const compressToLzma = rawBuf => {
      const tmp = new ByteArray();
      for (const b of rawBuf) tmp.writeByte(b);
      tmp.compress('lzma');
      tmp.position = 0;
      const out = [];
      while (tmp.bytesAvailable > 0) out.push(tmp.readUnsignedByte());
      return Buffer.from(out);
    };

    const zwsAvm2 = wrapSwf('ZWS', 13, 100, 60, 30, 2, avm2Tags, compressToLzma);
    const zwsBa = new ByteArray();
    for (const b of zwsAvm2) zwsBa.writeByte(b);

    const zwsLoader = new Loader();
    rootClip.addChild(zwsLoader);
    zwsLoader.loadBytes(zwsBa);
    await new Promise(r => setTimeout(r, 25));

    assert.equal(zwsLoader.contentLoaderInfo.contentType, 'application/x-shockwave-flash');
    assert.equal(zwsLoader.contentLoaderInfo.swfVersion, 13);
    assert.equal(zwsLoader.contentLoaderInfo.actionScriptVersion, 3);
    assert.equal(zwsLoader.contentLoaderInfo.frameRate, 30);
    assert.equal(zwsLoader.contentLoaderInfo.width, 100);
    assert.equal(zwsLoader.contentLoaderInfo.height, 60);

    const mc2 = zwsLoader.content;
    assert.equal(prog.is(mc2, 'flash.display.MovieClip'), true);
    assert.equal(mc2.totalFrames, 2);
    assert.equal(mc2.currentFrame, 1);
    assert.equal(mc2.avm2Count, 7, 'AVM2 document constructor set avm2Count = 7');
    assert.ok(traceCalls.some(row => row[0] === 'avm2-ctor'));
    assert.ok(traceCalls.some(row => row[0] === 'avm2-f1'));
    const frameTrace = traceCalls.map(row => row[0]);
    const firstFrame = frameTrace.indexOf('avm2-f1');
    assert.deepEqual(frameTrace.slice(firstFrame + 1, firstFrame + 7), ['9', '7', 'NaN', '2147483647', '0', '2147483647']);

    const zSnap1 = new BitmapData(100, 60, true, 0);
    zSnap1.draw(zwsLoader);
    assert.equal(zSnap1.getPixel32(16, 16) >>> 0, 0xff00cc66);

    mc2.gotoAndStop(2);
    host.dispatchScripts();
    assert.equal(mc2.currentFrame, 2);
    assert.equal(mc2.avm2Count, 202, 'AVM2 addFrameScript frame 2 hook executed');
    assert.ok(traceCalls.some(row => row[0] === 'avm2-f2'));

    const zSnap2 = new BitmapData(100, 60, true, 0);
    zSnap2.draw(zwsLoader);
    assert.equal(zSnap2.getPixel32(56, 16) >>> 0, 0xff00cc66);

    mc2.prevFrame();
    host.dispatchScripts();
    assert.equal(mc2.currentFrame, 1);
    assert.equal(mc2.avm2Count, 202, 'returning to frame 1 preserves instance state');
    assert.equal(traceCalls.filter(row => row[0] === 'avm2-ctor').length, 1);
    zwsLoader.unload();
    assert.equal(zwsLoader.content, null);
    assert.equal(zwsLoader.numChildren, 0);

    for (const bmp of [snap1, snap2, snap3, zSnap1, zSnap2]) bmp.dispose();
  } finally {
    host.disposeFamily();
    player.free();
  }
});

test('SWF loader blocks constructor/__proto__/prototype sandbox escapes, escapes strict-mode control strings, surfaces warnings, and cleans up repeated loadBytes+unload cycles', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  const avm1PushStr = str => {
    const b = Buffer.from(str + '\0', 'utf8');
    const out = Buffer.alloc(1 + 2 + 1 + b.length);
    out[0] = 0x96;
    out.writeUInt16LE(1 + b.length, 1);
    out[3] = 0;
    b.copy(out, 4);
    return out;
  };
  const avm1PushInt = n => {
    const out = Buffer.alloc(1 + 2 + 1 + 4);
    out[0] = 0x96;
    out.writeUInt16LE(5, 1);
    out[3] = 7; // integer type
    out.writeInt32LE(n, 4);
    return out;
  };

  // 1. AVM1 SWF attempting:
  //    - `[]["filter"]["constructor"]("globalThis.__avm1Escaped = 1; return 99;")()`
  //    - `({})["__proto__"].polluted = 1`
  //    - strict-mode octal-like control strings "\x001", "\x008", and "\u2028"
  //    - unsupported GetURL (0x83) opcode producing a deduplicated bundle warning
  const getUrlBody = Buffer.from('https://example.test/\0_blank\0', 'utf8');
  const getUrlOp = Buffer.alloc(3 + getUrlBody.length);
  getUrlOp[0] = 0x83;
  getUrlOp.writeUInt16LE(getUrlBody.length, 1);
  getUrlBody.copy(getUrlOp, 3);

  const avm1SandboxAction = Buffer.concat([
    // arr = [] (InitArray count=0 -> 0x42)
    avm1PushInt(0), Buffer.from([0x42]),
    // fn = arr["filter"] (GetMember -> 0x4e)
    avm1PushStr('filter'), Buffer.from([0x4e]),
    // ctor = fn["constructor"] -> MUST be undefined!
    avm1PushStr('constructor'), Buffer.from([0x4e]),
    avm1PushStr('avm1CtorLookup'), Buffer.from([0x3c]), // DefineLocal: var avm1CtorLookup = ... (Wait: stack order for 0x1d SetVariable is name, val)
    // Store via this.ctorBlocked = (([]["filter"]["constructor"]) === undefined)
    avm1PushStr('ctorVal'),
    avm1PushInt(0), Buffer.from([0x42]),
    avm1PushStr('filter'), Buffer.from([0x4e]),
    avm1PushStr('constructor'), Buffer.from([0x4e]),
    Buffer.from([0x1d]), // SetVariable: ctorVal = []["filter"]["constructor"]

    // Attempt `({})["__proto__"]["polluted"] = 1`:
    // obj = {} (InitObject count=0 -> 0x43), proto = obj["__proto__"], SetMember("polluted", 1)
    avm1PushInt(0), Buffer.from([0x43]),
    avm1PushStr('__proto__'), Buffer.from([0x4e]),
    avm1PushStr('polluted'), avm1PushInt(1), Buffer.from([0x4f]),

    // Strict-mode control strings ("\x01" + "1" = "\x011", "\u2028"): Note AVM1 C-strings cannot contain literal NUL,
    // so we test "\x078" + "\u2028" in AVM1 and "\x001" + "\x008" + "\u2028" in AVM2 UTF-8 pool!
    avm1PushStr('lineSepVal'), avm1PushStr('ok\u2028after'), Buffer.from([0x1d]),

    // GetURL opcode (now supported via hardened __nfSwfGetURL) + two unsupported 0x7f opcodes -> deduplicated warning
    getUrlOp,
    Buffer.from([0x7f, 0x7f]),
    Buffer.from([0x00]),
  ]);

  // Also test PlaceObject3 with unsupported blendMode=99 for PlaceObject3 warning deduplication
  const po3 = new BitWriter();
  po3.writeU8(0x06); // flags1: HasMatrix | HasCharacter
  po3.writeU8(0x02); // flags2: HasBlendMode
  po3.writeU16(1);   // depth 1
  po3.writeU16(1);   // charId 1
  po3.writeU8(0);    // identity matrix (hasScale=0, hasRotate=0, nTranslateBits=0)
  po3.align();
  po3.writeU8(99);   // invalid blend_mode = 99 (unsupported in SWF loader -> warning)

  const avm1Swf = wrapSwf('FWS', 8, 80, 60, 24, 1, [
    makeSwfTag(69, Buffer.from([0x00, 0, 0, 0])),
    makeSolidRectShapeTag(1, 10, 10, 0x112233),
    makeSwfTag(70, po3.toBuffer()), // PlaceObject3
    makeSwfTag(12, avm1SandboxAction),
    makeSwfTag(1, Buffer.alloc(0)),
  ]);

  // Verify decoded bundle warnings directly via decode_swf_bundle_json
  const decodedAvm1 = JSON.parse(runtimeWasm.decode_swf_bundle_json(avm1Swf));
  assert.ok(Array.isArray(decodedAvm1.warnings));
  assert.equal(decodedAvm1.warnings.filter(w => w.includes('0x7F')).length, 1, 'duplicate unsupported opcode warnings are deduplicated');
  assert.ok(decodedAvm1.warnings.some(w => w.includes('PlaceObject3 blendMode 99')), 'invalid PlaceObject3 blendMode emits warning');

  // 2. Build an AVM2 SWF attempting:
  //    - `[]["filter"]["constructor"]("globalThis.__avm2Escaped = 1; return 77;")()`
  //    - `(function(){})["constructor"]` via 0x40 newfunction
  //    - `({})["__proto__"].polluted = 1`
  //    - strict-mode strings "\x001", "\x008", and "\u2028"
  //    - non-root SymbolClass (cid=1) warning
  function buildHardenedTestAvm2Tag() {
    const abc = [];
    abc.push(16, 0, 46, 0);
    writeU30(abc, 1); writeU30(abc, 1); writeU30(abc, 1);
    const strings = [
      '',
      '', // 1: empty package ns
      'SandboxDoc', // 2
      'Object', // 3
      'filter', // 4
      'constructor', // 5
      'return 77', // 6
      '__proto__', // 7
      'polluted', // 8
      'ctorResult', // 9
      'stubCtorResult', // 10
      'strictStr', // 11
      '\x001|\x008|\u2028|\u2029', // 12: strict-mode octal-like escapes + line separators!
    ];
    writeU30(abc, strings.length);
    for (let i = 1; i < strings.length; i++) {
      const b = Buffer.from(strings[i], 'utf8');
      writeU30(abc, b.length);
      for (const c of b) abc.push(c);
    }
    writeU30(abc, 2); abc.push(0x16); writeU30(abc, 1); // PackageNamespace("")
    writeU30(abc, 1); // ns_sets
    // multinames:
    // 1: SandboxDoc(2), 2: Object(3), 3: filter(4), 4: constructor(5), 5: __proto__(7),
    // 6: polluted(8), 7: ctorResult(9), 8: stubCtorResult(10), 9: strictStr(11)
    const mnStrIds = [2, 3, 4, 5, 7, 8, 9, 10, 11];
    writeU30(abc, 1 + mnStrIds.length);
    for (const sid of mnStrIds) {
      abc.push(0x07); writeU30(abc, 1); writeU30(abc, sid);
    }
    // methods: 4 (0: cinit, 1: iinit, 2: script_init, 3: dummyClosure)
    writeU30(abc, 4);
    for (let m = 0; m < 4; m++) {
      writeU30(abc, 0); writeU30(abc, 0); writeU30(abc, 0); abc.push(0);
    }
    writeU30(abc, 0); // metadata
    writeU30(abc, 1); // 1 class
    writeU30(abc, 1); writeU30(abc, 2); abc.push(0); writeU30(abc, 0); writeU30(abc, 1); writeU30(abc, 0);
    writeU30(abc, 0); writeU30(abc, 0);
    writeU30(abc, 1); writeU30(abc, 2); writeU30(abc, 0);

    const iinitCode = [
      // this.ctorResult = []["filter"]["constructor"]
      0xd0, // getlocal_0
      0x56, 0, // newarray(0) -> []
      0x66, 3, // getproperty("filter")
      0x66, 4, // getproperty("constructor") -> MUST be undefined
      0x61, 7, // setproperty("ctorResult")

      // this.stubCtorResult = (newfunction 3)["constructor"] (method 3 has body -> hardened __nfSwfFn)
      // plus bodiless newfunction(0) -> hardened stub warning
      0xd0, // getlocal_0
      0x40, 3, // newfunction(3) -> __nfSwfFn(...)
      0x66, 4, // getproperty("constructor") -> MUST be undefined
      0x61, 8, // setproperty("stubCtorResult")
      0x40, 0, // newfunction(0) -> bodiless method triggers warning & __nfSwfStubFn()
      0x29,    // pop

      // ({})["__proto__"]["polluted"] = 1
      0x55, 0, // newobject(0) -> {}
      0x66, 5, // getproperty("__proto__") -> undefined
      0x24, 1, // pushbyte(1)
      0x61, 6, // setproperty("polluted") -> no-op via __nfSwfSet

      // this.strictStr = "\x001|\x008|\u2028|\u2029"
      0xd0,
      0x2c, 12, // pushstring(12)
      0x61, 9, // setproperty("strictStr")

      0x47, // returnvoid
    ];
    const dummyBody = [0x47];
    writeU30(abc, 2);
    for (const [mid, code] of [[1, iinitCode], [3, dummyBody]]) {
      writeU30(abc, mid); writeU30(abc, 8); writeU30(abc, 4); writeU30(abc, 0); writeU30(abc, 4);
      writeU30(abc, code.length);
      for (const b of code) abc.push(b);
      writeU30(abc, 0); writeU30(abc, 0);
    }
    const prefix = Buffer.from([1, 0, 0, 0, ...Buffer.from('sandbox\0', 'utf8')]);
    return makeSwfTag(82, Buffer.concat([prefix, Buffer.from(abc)]));
  }

  const symPayload = new BitWriter();
  symPayload.writeU16(2);
  symPayload.writeU16(0); symPayload.writeCString('SandboxDoc');
  symPayload.writeU16(1); symPayload.writeCString('NonRootLinkage');

  const avm2Swf = wrapSwf('FWS', 13, 80, 60, 30, 1, [
    makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
    makeSolidRectShapeTag(1, 10, 10, 0x445566),
    buildHardenedTestAvm2Tag(),
    makeSwfTag(76, symPayload.toBuffer()),
    makeSwfTag(1, Buffer.alloc(0)),
  ]);

  const decodedAvm2 = JSON.parse(runtimeWasm.decode_swf_bundle_json(avm2Swf));
  assert.ok(decodedAvm2.warnings.some(w => w.includes('newfunction')), 'AVM2 newfunction closure emits warning');
  assert.ok(decodedAvm2.warnings.some(w => w.includes('NonRootLinkage')), 'non-root SymbolClass emits warning');

  const baseProj = {
    format_version: 3,
    name: 'Hardened SWF Host',
    width: 160,
    height: 120,
    fps: 30,
    background: [255, 255, 255, 255],
    root: 'root',
    resources: [],
    symbols: [{
      id: 'root', name: 'Main', kind: 'movie_clip',
      timeline: { frame_count: 1, layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }], scripts: [] },
    }],
  };

  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProj));
  const functionsMap = new Map();
  const { host } = createRuntimeHost(root, player, [], {
    project: baseProj,
    bundle: { project: baseProj },
    functions: functionsMap,
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const rootClip = host.proxyFor([]);

    const toBa = buf => {
      const ba = new ByteArray();
      for (const b of buf) ba.writeByte(b);
      return ba;
    };

    // Execute AVM1 sandbox test SWF
    const l1 = new Loader();
    rootClip.addChild(l1);
    l1.loadBytes(toBa(avm1Swf));
    await new Promise(r => setTimeout(r, 20));
    assert.equal(l1.content.ctorVal, undefined, 'AVM1 []["filter"]["constructor"] must be blocked');
    assert.equal(({}).polluted, undefined, 'AVM1 ({})["__proto__"].polluted must not pollute Object.prototype');
    assert.equal(l1.content.lineSepVal, 'ok\u2028after', 'AVM1 \\u2028 string literal executes cleanly in strict mode');
    l1.unload();

    // Execute AVM2 sandbox + strict-mode control-string test SWF across repeated loadBytes + unload() cycles
    const l2 = new Loader();
    l2.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('L2 ioError: ' + e.text); });
    rootClip.addChild(l2);
    for (let cycle = 0; cycle < 6; cycle++) {
      l2.loadBytes(toBa(avm2Swf));
      await new Promise(r => setTimeout(r, 15));
      assert.equal(l2.content.ctorResult, undefined, 'AVM2 []["filter"]["constructor"] must be blocked');
      assert.equal(l2.content.stubCtorResult, undefined, 'AVM2 newfunction stub .constructor must be undefined');
      assert.equal(({}).polluted, undefined, 'AVM2 ({})["__proto__"].polluted must not pollute Object.prototype');
      assert.equal(l2.content.strictStr, '\x001|\x008|\u2028|\u2029', 'AVM2 \\x001, \\x008, \\u2028, \\u2029 execute without strict SyntaxError');
      assert.ok(functionsMap.size > 0, 'mounted SWF registers compiled script');
      l2.unload();
      assert.equal(functionsMap.size, 0, `cycle ${cycle}: Loader.unload() deletes child functions entries`);
      assert.equal(baseProj.resources.length, 0, `cycle ${cycle}: Loader.unload() retires child resources`);
    }

    // Reparenting loader.content to stage or another container before loader.unload() must keep
    // child frame scripts & resources alive until the reparented clip is finally removed.
    const repSymPayload = new BitWriter();
    repSymPayload.writeU16(1);
    repSymPayload.writeU16(0);
    repSymPayload.writeCString('MainDoc');
    const reparentSwf = wrapSwf('FWS', 13, 80, 60, 30, 2, [
      makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
      makeSolidRectShapeTag(1, 12, 12, 0x2288cc),
      makePlaceObject2({ depth: 1, charId: 1, txPx: 4, tyPx: 4 }),
      makeAvm2DoAbc2Tag(),
      makeSwfTag(76, repSymPayload.toBuffer()),
      makeSwfTag(1, Buffer.alloc(0)), // frame 1
      makePlaceObject2({ depth: 1, txPx: 20, tyPx: 4, move: true }),
      makeSwfTag(1, Buffer.alloc(0)), // frame 2
    ]);

    const Sprite = prog.type('flash.display.Sprite');
    const holderSprite = new Sprite();
    rootClip.addChild(holderSprite);

    for (const targetParent of [rootClip, holderSprite]) {
      const l3 = new Loader();
      l3.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('L3 ioError: ' + e.text); });
      rootClip.addChild(l3);
      l3.loadBytes(toBa(reparentSwf));
      await new Promise(r => setTimeout(r, 15));

      const reparented = l3.content;
      assert.equal(reparented.avm2Count, 7, 'reparented AVM2 SWF initialized on frame 1');
      targetParent.addChild(reparented);
      l3.unload();
      rootClip.removeChild(l3);

      assert.equal(l3.content, null);
      assert.ok(functionsMap.size > 0, 'reparented content retains compiled scripts after loader.unload()');

      reparented.gotoAndStop(2);
      host.dispatchScripts();
      assert.equal(reparented.currentFrame, 2);
      assert.equal(reparented.avm2Count, 202, 'reparented content executes frame 2 script after loader.unload()');

      targetParent.removeChild(reparented);
      assert.equal(functionsMap.size, 0, 'detaching reparented unloaded content releases child functions');
      assert.equal(baseProj.resources.length, 0, 'detaching reparented unloaded content releases child resources');
    }
  } finally {
    delete ({}).polluted;
    host.disposeFamily();
    player.free();
  }
});

// Exact SWF bytes published by `neoflash-export` in `crates/neoflash-export/src/swf/tests_t414.rs`:
// - `t416_avm1_function_expressions_nested_closures_try_fscommand_and_placeobject3`
// - `t416_avm2_nested_closures_super_symbolclass_sprite_and_abc_verifier_metrics`
const NEOFLASH_EXPORT_T416_AVM1_B64 =
  'RldTCFYHAABoABLAAAOEAAAYAQBEEQAAAABDAv///yEIAQBQAPAADwABANwoPP8AETQlxeAAOIAPBxiAAOIARAAA0gkCAAIAhgYGAQABAABAAEAAAACjESYHAQACABSgHgBiYWRnZQABAgDM//8AAAYAAAAGAAACIQQBPwPRBgAAjhkAbWFrZUNvdW50ZXIAAQACKAABc2VlZACpAJYIAABzdGVwQnkAjg8AAAEAAigAAWRlbHRhAFIAlggAAHNoYWRvdwCWBQAHAQAAADyWBwAAY291bnQAlgcAAGNvdW50AByWAgAEAUeWCAAAc2hhZG93ABxHlgUABwEAAAALHZYHAABjb3VudAAcPjyWBwAAY291bnQAlgIABAE8jgsAAAEAAigAAWQAGgCWAgAEAZYFAAcBAAAAlggAAHN0ZXBCeQA9Pj6OHABtYXBSZWR1Y2UAAgADKAABaXRlbXMAAmZuAKoAlgUAAGFjYwCWBQAHAAAAADyWBQAAaWR4AJYFAAcAAAAAPJYFAABpZHgAHJYCAAQBlggAAGxlbmd0aABOSBKdAgBdAJYFAABhY2MAlgUAAGFjYwAclgUAAGlkeAAclgIABAGWBQAAaWR4ABxOlgUABwIAAACWAgAEApYBAANSRx2WBQAAaWR4AJYFAABpZHgAHJYFAAcBAAAARx2ZAgCC/5YFAABhY2MAHD6WCAAAc2hhZG93AJYFAAeEAwAAHZYLAABhZGRPZmZzZXQAjg4AAAIAAygAAWEAAmIADACWAgAEAZYCAAQCRz4dlgYAAGZhY3QAjgsAAAEAAiAAAW4AcgCWCgAAc2VsZkZhY3QAlgsAAGFyZ3VtZW50cwAclggAAGNhbGxlZQBOPJYCAAQBlgUABwEAAABnEhKdAgAJAJYFAAcBAAAAPpYCAAQBlgIABAGWBQAHAQAAAAuWBQAHAQAAAJYKAABzZWxmRmFjdAA9DD4dlgQAAGMxAJYFAAcKAAAAlgUABwEAAACWDQAAbWFrZUNvdW50ZXIAPR2WBAAAcjEAlgUABwQAAACWBQAHAQAAAJYEAABjMQA9HZYEAAByMgCWBQAHBgAAAJYFAAcBAAAAlgQAAGMxAD0dlgcAAGNiU3VtAI4QAAACAAMoAAF2AAJpZHgAFQCWAgAEAZYCAAQClgUABwEAAABHDD6WBQAHAgAAAJYFAAcJAAAAlgUABwEAAACWBQAHBAAAAJYFAAcEAAAAQpYFAAcCAAAAlgsAAG1hcFJlZHVjZQA9HZYGAABudW1zAJYFAAcCAAAAlgUABwkAAACWBQAHAQAAAJYFAAcEAAAAlgUABwQAAABCHY4OAAACAAMoAAFhAAJiAAwAlgIABAKWAgAEAQs+lgUABwEAAACWBgAAbnVtcwAclgYAAHNvcnQAUheWBQAAcGtnAJYIAABXaWRnZXQAjgsAAAEAAigAAXYAIQCWBgAAdGhpcwAclgUAAHZhbACWAgAEAZYFAAcCAAAADE+WBgAAY2FsYwCOCwAAAQACKAABeAAPAJYCAAQBlgUABwcAAABHPpYFAAcCAAAAQx2WAwAAdwCWBQAHCAAAAJYFAAcBAAAAlgUAAHBrZwAclggAAFdpZGdldABTHZYJAABpaWZlVmFsAJYFAAcFAAAAlgUABwEAAACOCwAAAQACKAABawAPAJYCAAQBlgUABwMAAAAMPpYBAANSHZYIAAB0cnlMb2cAlgIAAAAdjwoAAyoAKAAgAGV4AJYIAAB0cnlMb2cAlggAAHRyeUxvZwAclgMAAFQARx2WBwAAZXJyNDIAKpYIAAB0cnlMb2cAlggAAHRyeUxvZwAclgMAADoAR5YEAABleAAcRx2WCAAAdHJ5TG9nAJYIAAB0cnlMb2cAHJYEAAA6RgBHHYMbAEZTQ29tbWFuZDphdm0xU3RhdHVzAHJlYWR5AIMqAGphdmFzY3JpcHQ6Z2xvYmFsVGhpcy5fX25mWHNzQXZtMT0xAF9zZWxmAJYGAAB0aGlzAByWEQAAZXhwb3J0ZWRDbG9zdXJlAJYEAABjMQAcT5YGAAB0aGlzAByWDAAAc29ydGVkTnVtcwCWBgAAbnVtcwAcT5YGAAB0aGlzAByWCQAAc3VtbWFyeQCWBQAHBAAAAJYFAAcDAAAAlgUABwIAAACWCwAAYWRkT2Zmc2V0AD2WAwAAfABHlgUABwUAAACWBQAHAQAAAJYGAABmYWN0AD1HlgMAAHwAR5YEAAByMQAcR5YDAAAsAEeWBAAAcjIAHEeWAwAALABHlggAAHNoYWRvdwAcR5YDAAB8AEeWBwAAY2JTdW0AHEeWAwAAfABHlgMAAHcAHJYFAAB2YWwATkeWAwAALABHlgUABwUAAACWBQAHAQAAAJYFAABwa2cAHJYGAABjYWxjAFJHlgMAACwAR5YJAABpaWZlVmFsABxHlgMAAHwAR5YIAAB0cnlMb2cAHEdPlgYAAHRoaXMAHJYJAABzdW1tYXJ5AE4mBwBAAAAA';

const NEOFLASH_EXPORT_T416_AVM2_B64 =
  'RldTCkMFAABoABLAAAOEAAAYAQBEEQgAAABDAv///+oUAQBYAEYAAMgAWABGAADIAAABACig3P8AETQlzRgADiADIc7oAA4gBOAA0gkCAAIAhgYGAQABAABAAEAAAAC/FJQEAAABAAAAZnJhbWUxABAALgAAAAAqAAZPYmplY3QOYWRkRnJhbWVTY3JpcHQIQmFzZUNhcmQNZmxhc2guZGlzcGxheQlNb3ZpZUNsaXAMZmxhc2guZXZlbnRzD0V2ZW50RGlzcGF0Y2hlcg1EaXNwbGF5T2JqZWN0EUludGVyYWN0aXZlT2JqZWN0FkRpc3BsYXlPYmplY3RDb250YWluZXIGU3ByaXRlA3RhZwVsYWJlbAJCKAEpBnByZWZpeARpbml0CUNoaWxkQ2FyZA1mcmFtZTJWaXNpdGVkBmZyYW1lMgRzdG9wBitDaGlsZAZzcHJpdGUCPkMHTWFpbkRvYw5jbG9zdXJlU3VtbWFyeQ1zcHJpdGVTdW1tYXJ5DWV4cG9ydGVkQWRkZXIFb3V0ZXIBeAVib251cwF5C3J1bkNhbGxiYWNrAmNiAXYBbghzZWxmRmFjdAEsBGNhcmQFdHJhY2UEFgEWBRYHABsHAQIHAQMHAQQHAgYHAwgHAgkHAgoHAgsHAgwHAQ0HAQ4HARMHARQHARUHARYHARoHARsHARwHAR0HAR4HAR8HASAHASIHASYHASgHASkPAAAAAAAAAAABAAAAgBEAAAAAAAAAAAAAAAAAAAAAAAAAAAEAAACCHwEAAACAIQIAAAAAgCMkAAAAAgEAAACAJQEAAACAJQAAAAAAAwMEAAACAgoAAAAACwEAAQwDAAAGAw0AAAAADgEABAsBAAUQBAAACwURAAAAABIAAAAAEwAAAAAUAQAIFwEACgAAAwAHAAEOAwMEAQAMBAIBEAQDAg8AAwEICQPQMEcAAAEEAQkKDdAwLA/QZgqgLBCgSEcAAAIEAgkKD9Aw0EkA0CwSYQrQ0WEKRwAAAwMBCQoD0DBHAAAEBAEKCw3QMNAlTWENXQ9PDwBHAAAFBAEKCwvQMNBFCwAsF6BIRwAABgUBCgsf0DDQLBhJAV0CJQFgDk8CAtAlAGEN0NBmCiwZoGEKRwAABwMBCAkD0DBHAAAJBQILDBrQMGcKZwpsAiUBoG0CZwpsAdGgZwpsAqBIRwAACAQDCQsV0DBXKtYwZQHRbQFlASUCbQJACUhHAAIVAAEAABYAAgAACgcDCQoS0DDR0NJBAdHQ0iUBoEEBoEhHAAAMBAILDAjQMNElA6JIRwAADQcCCwwc0DDRJQGuEgMAACUBSNFnCmwB0NElAaFBAaJIRwAACwcHCQt+0DBXKmMGMNBJANAsAWER0CwBYRJgFNAlCkEBgtXR0CUFQQGC1tHQJQVBAYLXYBfQQAwlBEECgmMEQA0qZQErbQGCYwXQ0WET0NIsJ6DToCwnoGIEoCwnoGIF0CUFQQGgYRHQZhkgq5YSCQAA0NBmGUYLAGESXRrQZhFPGgFHAAEYAAEAAA4EAQEKc9AwZQBgATBgBTBgBjBgBzBgCDBgCTBgBDBgBFgAHR0dHR0dHWgDZQBgATBgBTBgBjBgBzBgCDBgCTBgBDBgAzBgA1gBHR0dHR0dHR1oDGUAYAEwYAUwYAYwYAcwYAgwYAkwYAQwYARYAh0dHR0dHR1oEEcAABgTAgACAENoaWxkQ2FyZAAAAE1haW5Eb2MAqhEmBwEAAgAUyCgAY2FyZAABABEiM+YAAAUAAAAFABDJAAAAAAQAgAEhAwFAAAAA';

test('T-416: Loader.loadBytes executes neoflash-export AVM1/AVM2 closures, DefineFunction/DefineFunction2 preload flags, With/Try/FSCommand, SymbolClass child sprites, PlaceObject3 filters/blends, and blocks Function constructor escapes', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  const avm1ExportedSwf = Buffer.from(NEOFLASH_EXPORT_T416_AVM1_B64, 'base64');
  const avm2ExportedSwf = Buffer.from(NEOFLASH_EXPORT_T416_AVM2_B64, 'base64');

  const avm1PushStr = str => {
    const b = Buffer.from(str + '\0', 'utf8');
    const out = Buffer.alloc(1 + 2 + 1 + b.length);
    out[0] = 0x96;
    out.writeUInt16LE(1 + b.length, 1);
    out[3] = 0;
    b.copy(out, 4);
    return out;
  };
  const avm1PushInt = n => {
    const out = Buffer.alloc(8);
    out[0] = 0x96;
    out.writeUInt16LE(5, 1);
    out[3] = 7;
    out.writeInt32LE(n | 0, 4);
    return out;
  };
  const avm1PushReg = r => Buffer.from([0x96, 2, 0, 4, r & 0xff]);

  // Hand-crafted AVM1 SWF exercising:
  // - ActionDefineFunction (0x9B) named `v1Add(a, b)`
  // - ActionDefineFunction2 (0x8E) `BaseCls` & `SubCls` + ActionExtends (0x69) + `preload_this(0x01) | preload_arguments(0x04) | preload_super(0x10) | preload_root(0x40) | preload_parent(0x80) | preload_global(0x100)`
  // - ActionWith (0x94) reading & writing scope object + 20-deep nested ActionWith bounded at <= 16
  // - ActionTry (0x8F) catch-in-register + finally
  const buildAvm1LowLevelSwf = () => {
    // 1. 0x9B `function v1Add(a, b) { return a + b; }`
    const v1Body = Buffer.concat([
      avm1PushStr('a'), Buffer.from([0x1c]),
      avm1PushStr('b'), Buffer.from([0x1c]),
      Buffer.from([0x47, 0x3e]),
    ]);
    const v1Hdr = new BitWriter();
    v1Hdr.writeCString('v1Add');
    v1Hdr.writeU16(2);
    v1Hdr.writeCString('a');
    v1Hdr.writeCString('b');
    v1Hdr.writeU16(v1Body.length);
    const v1HdrBuf = v1Hdr.toBuffer();
    const defFn1 = Buffer.alloc(3 + v1HdrBuf.length + v1Body.length);
    defFn1[0] = 0x9b;
    defFn1.writeUInt16LE(v1HdrBuf.length, 1);
    v1HdrBuf.copy(defFn1, 3);
    v1Body.copy(defFn1, 3 + v1HdrBuf.length);

    // 2. 0x8E `BaseCls(seed)`: preload_this (0x01) -> reg1 = this, param seed in reg2 -> this.baseSeed = reg2
    const baseBody = Buffer.concat([
      avm1PushReg(1), avm1PushStr('baseSeed'), avm1PushReg(2), Buffer.from([0x4f]),
      Buffer.from([0x00]),
    ]);
    const baseHdr = new BitWriter();
    baseHdr.writeCString('BaseCls');
    baseHdr.writeU16(1);
    baseHdr.writeU8(4);      // register_count = 4
    baseHdr.writeU16(0x0001); // preload_this
    baseHdr.writeU8(2);
    baseHdr.writeCString('seed');
    baseHdr.writeU16(baseBody.length);
    const baseHdrBuf = baseHdr.toBuffer();
    const defBase = Buffer.alloc(3 + baseHdrBuf.length + baseBody.length);
    defBase[0] = 0x8e;
    defBase.writeUInt16LE(baseHdrBuf.length, 1);
    baseHdrBuf.copy(defBase, 3);
    baseBody.copy(defBase, 3 + baseHdrBuf.length);

    // 3. 0x8E `SubCls(x, y)` with preload_this(0x01) | preload_arguments(0x04) | preload_super(0x10) | preload_root(0x40) | preload_parent(0x80) | preload_global(0x100) = 0x01D5:
    //    reg1=this, reg2=arguments, reg3=super, reg4=_root, reg5=_parent, reg6=_global, reg7=x, reg8=y
    //    Calls `super(x + y)` -> stack: [x+y, 1, reg3, undefined] -> 0x52 CallMethod, Pop
    //    Sets `this.argCount = reg2.length`, `this.hasGlobal = (reg6 != undefined)`, `this.sameRoot = (reg4 == this || reg4 != undefined)`
    const subBody = Buffer.concat([
      avm1PushReg(7), avm1PushReg(8), Buffer.from([0x47]), // x + y
      avm1PushInt(1),
      avm1PushReg(3), // super
      Buffer.from([0x96, 1, 0, 3]), // undefined
      Buffer.from([0x52, 0x17]), // ActionCallMethod + Pop
      avm1PushReg(1), avm1PushStr('argCount'), avm1PushReg(2), avm1PushStr('length'), Buffer.from([0x4e, 0x4f]),
      avm1PushReg(6), avm1PushStr('sharedFlag'), avm1PushInt(321), Buffer.from([0x4f]),
      avm1PushReg(1), avm1PushStr('gotRoot'), avm1PushReg(4), Buffer.from([0x4f]),
      avm1PushReg(1), avm1PushStr('gotParent'), avm1PushReg(5), Buffer.from([0x4f]),
      Buffer.from([0x00]),
    ]);
    const subHdr = new BitWriter();
    subHdr.writeCString('SubCls');
    subHdr.writeU16(2);
    subHdr.writeU8(10);
    subHdr.writeU16(0x01d5);
    subHdr.writeU8(7); subHdr.writeCString('x');
    subHdr.writeU8(8); subHdr.writeCString('y');
    subHdr.writeU16(subBody.length);
    const subHdrBuf = subHdr.toBuffer();
    const defSub = Buffer.alloc(3 + subHdrBuf.length + subBody.length);
    defSub[0] = 0x8e;
    defSub.writeUInt16LE(subHdrBuf.length, 1);
    subHdrBuf.copy(defSub, 3);
    subBody.copy(defSub, 3 + subHdrBuf.length);

    // Extends: SubCls extends BaseCls (stack: SubCls, BaseCls -> 0x69)
    const doExtends = Buffer.concat([
      avm1PushStr('SubCls'), Buffer.from([0x1c]),
      avm1PushStr('BaseCls'), Buffer.from([0x1c]),
      Buffer.from([0x69]),
    ]);

    // ActionWith: obj = { score: 50 }; with (obj) { score = score + 25; } this.withScore = obj.score;
    const withInner = Buffer.concat([
      avm1PushStr('score'),
      avm1PushStr('score'), Buffer.from([0x1c]),
      avm1PushInt(25), Buffer.from([0x47]),
      Buffer.from([0x1d]),
    ]);
    const withOp = Buffer.alloc(5 + withInner.length);
    withOp[0] = 0x94;
    withOp.writeUInt16LE(2, 1);
    withOp.writeUInt16LE(withInner.length, 3);
    withInner.copy(withOp, 5);

    // 20 nested ActionWith blocks to verify <= 16 scope-stack cap (outermost i=19 `leaf` is at depth 0, innermost i=0 `k0` is at depth 19 >= 16!)
    let deepWith = Buffer.concat([
      avm1PushStr('deepOuter'), avm1PushStr('leaf'), Buffer.from([0x1c, 0x1d]),
      avm1PushStr('deepHit'), avm1PushStr('k0'), Buffer.from([0x1c, 0x1d]),
    ]);
    for (let i = 0; i < 20; i++) {
      const initObj = Buffer.concat([
        avm1PushStr(i === 19 ? 'leaf' : `k${i}`), avm1PushInt(i + 100), avm1PushInt(1), Buffer.from([0x43]),
      ]);
      const w = Buffer.alloc(5 + deepWith.length);
      w[0] = 0x94;
      w.writeUInt16LE(2, 1);
      w.writeUInt16LE(deepWith.length, 3);
      deepWith.copy(w, 5);
      deepWith = Buffer.concat([initObj, w]);
    }

    // ActionTry with catch_in_register (reg 3) + finally
    const tryB = Buffer.concat([avm1PushStr('regBoom'), Buffer.from([0x2a])]);
    const catchB = Buffer.concat([avm1PushStr('caughtReg'), avm1PushReg(3), Buffer.from([0x1d])]);
    const finB = Buffer.concat([avm1PushStr('finRan'), avm1PushInt(1), Buffer.from([0x1d])]);
    const tryHdr = Buffer.alloc(8);
    tryHdr[0] = 0x07; // has_catch | has_finally | catch_in_reg
    tryHdr.writeUInt16LE(tryB.length, 1);
    tryHdr.writeUInt16LE(catchB.length, 3);
    tryHdr.writeUInt16LE(finB.length, 5);
    tryHdr[7] = 3;
    const tryOp = Buffer.alloc(3 + tryHdr.length + tryB.length + catchB.length + finB.length);
    tryOp[0] = 0x8f;
    tryOp.writeUInt16LE(tryHdr.length, 1);
    tryHdr.copy(tryOp, 3);
    tryB.copy(tryOp, 3 + tryHdr.length);
    catchB.copy(tryOp, 3 + tryHdr.length + tryB.length);
    finB.copy(tryOp, 3 + tryHdr.length + tryB.length + catchB.length);

    // 4. `probeThis()`: returns [this["Reflect"], this["Object"], this["Function"]]
    const probeBody = Buffer.concat([
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('Function'), Buffer.from([0x4e]),
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('Object'), Buffer.from([0x4e]),
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('Reflect'), Buffer.from([0x4e]),
      avm1PushInt(3), Buffer.from([0x42, 0x3e]),
    ]);
    const probeHdr = new BitWriter();
    probeHdr.writeCString('probeThis');
    probeHdr.writeU16(0);
    probeHdr.writeU16(probeBody.length);
    const probeHdrBuf = probeHdr.toBuffer();
    const defProbe = Buffer.alloc(3 + probeHdrBuf.length + probeBody.length);
    defProbe[0] = 0x9b;
    defProbe.writeUInt16LE(probeHdrBuf.length, 1);
    probeHdrBuf.copy(defProbe, 3);
    probeBody.copy(defProbe, 3 + probeHdrBuf.length);

    // 5. `retFinally()`: raw ActionTry { this.retFinLog = "T"; return 42; } finally { this.retFinLog = this.retFinLog + ":F"; }
    const rfTry = Buffer.concat([
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('retFinLog'), avm1PushStr('T'), Buffer.from([0x4f]),
      avm1PushInt(42), Buffer.from([0x3e]), // ActionReturn directly inside try!
    ]);
    const rfFin = Buffer.concat([
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('retFinLog'),
      avm1PushStr('this'), Buffer.from([0x1c]), avm1PushStr('retFinLog'), Buffer.from([0x4e]),
      avm1PushStr(':F'), Buffer.from([0x47, 0x4f]),
    ]);
    const rfTryHdr = Buffer.from([0x02, rfTry.length & 0xff, rfTry.length >>> 8, 0, 0, rfFin.length & 0xff, rfFin.length >>> 8, 0]);
    const rfTryOp = Buffer.alloc(3 + rfTryHdr.length + rfTry.length + rfFin.length);
    rfTryOp[0] = 0x8f;
    rfTryOp.writeUInt16LE(rfTryHdr.length, 1);
    rfTryHdr.copy(rfTryOp, 3);
    rfTry.copy(rfTryOp, 3 + rfTryHdr.length);
    rfFin.copy(rfTryOp, 3 + rfTryHdr.length + rfTry.length);
    const rfHdr = new BitWriter();
    rfHdr.writeCString('retFinally');
    rfHdr.writeU16(0);
    rfHdr.writeU16(rfTryOp.length);
    const rfHdrBuf = rfHdr.toBuffer();
    const defRetFinally = Buffer.alloc(3 + rfHdrBuf.length + rfTryOp.length);
    defRetFinally[0] = 0x9b;
    defRetFinally.writeUInt16LE(rfHdrBuf.length, 1);
    rfHdrBuf.copy(defRetFinally, 3);
    rfTryOp.copy(defRetFinally, 3 + rfHdrBuf.length);

    // Embedded tab in `java\tscript:` + `asfunction:` in ActionGetURL must both be blocked
    const tabXssBody = Buffer.from('java\tscript:globalThis.__nfXssTab=1\0_self\0', 'utf8');
    const tabXssOp = Buffer.alloc(3 + tabXssBody.length);
    tabXssOp[0] = 0x83;
    tabXssOp.writeUInt16LE(tabXssBody.length, 1);
    tabXssBody.copy(tabXssOp, 3);
    const asfnBody = Buffer.from('asfunction:v1Add,1\0\0', 'utf8');
    const asfnOp = Buffer.alloc(3 + asfnBody.length);
    asfnOp[0] = 0x83;
    asfnOp.writeUInt16LE(asfnBody.length, 1);
    asfnBody.copy(asfnOp, 3);

    const actions = Buffer.concat([
      defFn1,
      defBase,
      defSub,
      defProbe,
      defRetFinally,
      tabXssOp,
      asfnOp,
      doExtends,
      // this.v1Res = v1Add(11, 22)
      avm1PushStr('v1Res'), avm1PushInt(22), avm1PushInt(11), avm1PushInt(2), avm1PushStr('v1Add'), Buffer.from([0x3d, 0x1d]),
      // this.subInst = new SubCls(10, 15, 99)
      avm1PushStr('subInst'), avm1PushInt(99), avm1PushInt(15), avm1PushInt(10), avm1PushInt(3), avm1PushStr('SubCls'), Buffer.from([0x40, 0x1d]),
      // this.globalCheck = _global.sharedFlag
      avm1PushStr('globalCheck'), avm1PushStr('_global'), Buffer.from([0x1c]), avm1PushStr('sharedFlag'), Buffer.from([0x4e, 0x1d]),
      // ActionWith
      avm1PushStr('wObj'), avm1PushStr('score'), avm1PushInt(50), avm1PushInt(1), Buffer.from([0x43, 0x1d]),
      avm1PushStr('wObj'), Buffer.from([0x1c]), withOp,
      avm1PushStr('withScore'), avm1PushStr('wObj'), Buffer.from([0x1c]), avm1PushStr('score'), Buffer.from([0x4e, 0x1d]),
      deepWith,
      tryOp,
      Buffer.from([0x00]),
    ]);

    return wrapSwf('FWS', 8, 80, 60, 24, 1, [
      makeSwfTag(69, Buffer.from([0x00, 0, 0, 0])),
      makeSwfTag(12, actions),
      makeSwfTag(1, Buffer.alloc(0)),
    ]);
  };

  const baseProj = {
    format_version: 3,
    name: 'T416 Host',
    width: 160,
    height: 120,
    fps: 24,
    background: [255, 255, 255, 255],
    root: 'root',
    resources: [],
    symbols: [{
      id: 'root', name: 'Main', kind: 'movie_clip',
      timeline: { frame_count: 1, layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }], scripts: [] },
    }],
  };

  const fsCommands = [];
  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProj));
  const functionsMap = new Map();
  const { host, traceCalls } = createRuntimeHost(root, player, [], {
    project: baseProj,
    bundle: { project: baseProj },
    functions: functionsMap,
    external: {
      hostGlobal: {
        DoFSCommand: (cmd, args) => {
          fsCommands.push([cmd, args]);
        },
      },
    },
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const BitmapData = prog.type('flash.display.BitmapData');
    const rootClip = host.proxyFor([]);

    const toBa = buf => {
      const ba = new ByteArray();
      for (const b of buf) ba.writeByte(b);
      return ba;
    };

    const assertHardenedSwfCallable = (fn, label) => {
      assert.equal(typeof fn, 'function', `${label}: must be callable`);
      assert.equal(fn.constructor, undefined, `${label}: .constructor must be undefined`);
      assert.equal(fn.prototype?.constructor, undefined, `${label}: .prototype.constructor must be undefined`);
      const proto = Object.getPrototypeOf(fn);
      assert.notEqual(proto, Function.prototype, `${label}: prototype must not be Function.prototype`);
      assert.equal(proto?.constructor, undefined, `${label}: proto.constructor must be undefined`);
      assert.equal(Object.getPrototypeOf(proto), null, `${label}: proto chain must terminate at null`);
      assert.equal(fn.call?.constructor, undefined, `${label}: .call.constructor must be undefined`);
      assert.equal(fn.apply?.constructor, undefined, `${label}: .apply.constructor must be undefined`);
      assert.equal(fn.bind?.constructor, undefined, `${label}: .bind.constructor must be undefined`);
    };

    // 1. Load & execute exact `neoflash-export` AVM1 SWF (`NEOFLASH_EXPORT_T416_AVM1_B64`)
    const loaderFsEvents = [];
    const lAvm1 = new Loader();
    lAvm1.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('lAvm1 ioError: ' + e.text); });
    lAvm1.addEventListener('fscommand', e => { loaderFsEvents.push([e.command, e.args]); });
    rootClip.addChild(lAvm1);
    lAvm1.loadBytes(toBa(avm1ExportedSwf));
    await new Promise(r => setTimeout(r, 20));

    assert.equal(lAvm1.content.summary, '7|120|14,20,900|41|16,12,15|T:err42:F');
    assert.ok(traceCalls.some(row => row[0] === '7|120|14,20,900|41|16,12,15|T:err42:F'));
    assert.deepEqual([...lAvm1.content.sortedNums], [9, 4, 2, 1], 'AVM1 Array.sort(callback) sorted descending');
    assertHardenedSwfCallable(lAvm1.content.exportedClosure, 'AVM1 exportedClosure');
    assert.equal(lAvm1.content.exportedClosure(5), 25, 'AVM1 lexical closure retains and updates captured state');
    assert.deepEqual(fsCommands, [['avm1Status', 'ready']], 'ActionGetURL FSCommand routed to DoFSCommand');
    assert.deepEqual(loaderFsEvents, [['avm1Status', 'ready']], 'ActionGetURL FSCommand dispatched on Loader');
    assert.equal(globalThis.__nfXssAvm1, undefined, 'javascript: URL in ActionGetURL must NEVER execute');

    // Verify PlaceObject3 GlowFilter + Screen blendMode + cacheAsBitmap on `badge` child sprite
    const badgeClip = lAvm1.content.getChildByName('badge');
    assert.ok(badgeClip, 'AVM1 nested DefineSprite `badge` placed via PlaceObject3');
    assert.equal(badgeClip.blendMode, 'screen');
    assert.equal(badgeClip.cacheAsBitmap, true);
    assert.equal(badgeClip.filters.length, 1);

    const bmp1 = new BitmapData(80, 60, true, 0xffffffff);
    bmp1.draw(lAvm1);
    assert.notEqual(bmp1.getPixel32(24, 20) >>> 0, 0xffffffff, 'AVM1 PlaceObject3 filtered sprite rendered');
    bmp1.dispose();
    lAvm1.unload();

    // 2. Load & execute low-level AVM1 DefineFunction + DefineFunction2 preload flags + Extends/super + With (<= 16) + Try (catch in reg)
    const lLow = new Loader();
    lLow.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('lLow ioError: ' + e.text); });
    rootClip.addChild(lLow);
    lLow.loadBytes(toBa(buildAvm1LowLevelSwf()));
    await new Promise(r => setTimeout(r, 20));

    assert.equal(lLow.content.v1Res, 33, 'ActionDefineFunction (0x9B) named function executed');
    assert.equal(lLow.content.subInst.baseSeed, 25, 'ActionDefineFunction2 preload_super invoked BaseCls(x + y)');
    assert.equal(lLow.content.subInst.argCount, 3, 'ActionDefineFunction2 preload_arguments captured arguments.length');
    assert.equal(lLow.content.globalCheck, 321, 'ActionDefineFunction2 preload_global shared _global object');
    assert.equal(lLow.content.subInst.gotRoot, rootClip, 'ActionDefineFunction2 preload_root bound _root');
    assert.equal(lLow.content.withScore, 75, 'ActionWith (0x94) read and mutated scope object property');
    assert.equal(lLow.content.deepOuter, 119, 'Outer ActionWith within <= 16 depth resolves');
    assert.equal(lLow.content.deepHit, undefined, '20-deep nested ActionWith capped scope stack at <= 16');
    assert.equal(lLow.content.caughtReg, 'regBoom', 'ActionTry (0x8F) catch-in-register captured thrown value');
    assert.equal(lLow.content.finRan, 1, 'ActionTry (0x8F) finally block executed');
    assert.equal(lLow.content.retFinally(), 42, 'ActionReturn inside ActionTry returns expected value');
    assert.equal(lLow.content.retFinLog, 'T:F', 'ActionReturn inside ActionTry unwinds enclosing finally block before returning');
    assert.equal(globalThis.__nfXssTab, undefined, 'Embedded control char java\\tscript: URL in ActionGetURL must be blocked');
    // P0 regression: invoking child AVM1 closure with `this === globalThis` or `{ length: 1e9 }`
    assert.deepEqual(Reflect.apply(lLow.content.probeThis, globalThis, []), [undefined, undefined, undefined], 'AVM1 closure sanitizes this === globalThis');
    assert.deepEqual(lLow.content.probeThis.call(globalThis), [undefined, undefined, undefined], 'AVM1 fn.call(globalThis) sanitizes receiver');
    assert.deepEqual(lLow.content.probeThis.apply(globalThis, { length: 1e9 }), [undefined, undefined, undefined], 'AVM1 fn.apply clamps huge array-like length without OOM');
    lLow.unload();

    // 3. Load & execute exact `neoflash-export` AVM2 SWF (`NEOFLASH_EXPORT_T416_AVM2_B64`)
    const lAvm2 = new Loader();
    lAvm2.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('lAvm2 ioError: ' + e.text); });
    rootClip.addChild(lAvm2);
    lAvm2.loadBytes(toBa(avm2ExportedSwf));
    await new Promise(r => setTimeout(r, 20));

    assert.equal(lAvm2.content.closureSummary, '18,19,27,120', 'AVM2 outer/inner activation closure + callback + self-named recursive closure');
    assertHardenedSwfCallable(lAvm2.content.exportedAdder, 'AVM2 exportedAdder');
    assert.equal(lAvm2.content.exportedAdder(5), 20, 'AVM2 closure mutates outer activation slot across invocations');
    assert.equal(Reflect.apply(lAvm2.content.exportedAdder, globalThis, [5]), 21, 'AVM2 closure invoked via Reflect.apply(..., globalThis, ...) executes safely');
    assert.equal(lAvm2.content.exportedAdder.apply(globalThis, { length: 1e9, 0: 5 }), 22, 'AVM2 fn.apply clamps { length: 1e9 } without OOM');

    // Non-root SymbolClass child sprite (`ChildCard extends BaseCard`) + PlaceObject3 DropShadow & Multiply blend
    assert.equal(lAvm2.content.spriteSummary, 'B(sprite>C)+Child', 'ChildCard SymbolClass attached before MainDoc ctor with constructsuper + callsuper');
    const cardSprite = lAvm2.content.getChildByName('card');
    assert.ok(cardSprite, 'ChildCard sprite instance `card` exists on child root');
    assert.equal(cardSprite.label(), 'B(sprite>C)+Child');
    assert.equal(cardSprite.blendMode, 'multiply');
    assert.equal(cardSprite.cacheAsBitmap, true);
    assert.equal(cardSprite.filters.length, 1);
    assert.equal(cardSprite.frame2Visited, 0);

    // Render PlaceObject3 DropShadow + Multiply sprite via BitmapData.draw
    const bmp2 = new BitmapData(80, 60, true, 0xffffffff);
    bmp2.draw(lAvm2);
    assert.notEqual(bmp2.getPixel32(30, 24) >>> 0, 0xffffffff, 'AVM2 PlaceObject3 DropShadow + Multiply child sprite rendered');
    bmp2.dispose();

    // Advance ChildCard to frame 2 -> non-root SymbolClass `addFrameScript` hook executes!
    cardSprite.gotoAndStop(2);
    host.dispatchScripts();
    assert.equal(cardSprite.currentFrame, 2);
    assert.equal(cardSprite.frame2Visited, 77, 'Non-root SymbolClass DefineSprite executed frame 2 addFrameScript');

    lAvm2.unload();
    assert.equal(functionsMap.size, 0, 'Loader.unload() cleaned up all child SWF scripts');

    // 4. Non-root-only SymbolClass (`cid = 2 -> ChildOnly`, NO `cid = 0`) + AVM2 `Reflect.apply(fn, globalThis, [])` probe
    const buildChildOnlyAvm2Swf = () => {
      const spriteHdr = Buffer.alloc(4);
      spriteHdr.writeUInt16LE(2, 0); // charId = 2
      spriteHdr.writeUInt16LE(2, 2); // 2 frames
      const spriteTag = makeSwfTag(39, Buffer.concat([
        spriteHdr,
        makeSwfTag(1, Buffer.alloc(0)),
        makeSwfTag(1, Buffer.alloc(0)),
        makeSwfTag(0, Buffer.alloc(0)),
      ]));

      const abc = [16, 0, 46, 0];
      writeU30(abc, 1); writeU30(abc, 1); writeU30(abc, 1);
      const strs = ['', '', 'ChildOnly', 'MovieClip', 'addFrameScript', 'childConstructed', 'childFrame2', 'probeThis', 'Reflect', 'Object', 'Function'];
      writeU30(abc, strs.length);
      for (let i = 1; i < strs.length; i++) {
        const b = Buffer.from(strs[i], 'utf8');
        writeU30(abc, b.length);
        for (const c of b) abc.push(c);
      }
      writeU30(abc, 2); abc.push(0x16); writeU30(abc, 1);
      writeU30(abc, 1);
      // mn: 1=ChildOnly(2), 2=MovieClip(3), 3=addFrameScript(4), 4=childConstructed(5), 5=childFrame2(6), 6=probeThis(7), 7=Reflect(8), 8=Object(9), 9=Function(10)
      writeU30(abc, 10);
      for (let sid = 2; sid <= 10; sid++) {
        abc.push(0x07); writeU30(abc, 1); writeU30(abc, sid);
      }
      // methods: 0=cinit, 1=iinit, 2=frame2Fn, 3=probeFn, 4=script_init
      writeU30(abc, 5);
      for (let m = 0; m < 5; m++) {
        writeU30(abc, 0); writeU30(abc, 0); writeU30(abc, 0); abc.push(0);
      }
      writeU30(abc, 0);
      writeU30(abc, 1); // 1 class: ChildOnly
      writeU30(abc, 1); writeU30(abc, 2); abc.push(0); writeU30(abc, 0); writeU30(abc, 1); writeU30(abc, 0);
      writeU30(abc, 0); writeU30(abc, 0);
      writeU30(abc, 1); writeU30(abc, 4); writeU30(abc, 0);

      const iinitCode = [
        0xd0, 0x30,
        0xd0, 0x49, 0, // constructsuper 0
        0xd0, 0x24, 1, 0x61, 4, // this.childConstructed = 1
        0xd0, 0x40, 3, 0x61, 6, // this.probeThis = newfunction(3)
        0x5d, 3, 0x24, 1, 0x40, 2, 0x4f, 3, 2, // addFrameScript(1, newfunction(2))
        0x47,
      ];
      const frame2Code = [0xd0, 0x24, 88, 0x61, 5, 0x47]; // this.childFrame2 = 88
      // probeFn: return [this["Reflect"], this["Object"], this["Function"]]
      const probeCode = [
        0xd0, 0x66, 7,
        0xd0, 0x66, 8,
        0xd0, 0x66, 9,
        0x56, 3,
        0x48,
      ];
      writeU30(abc, 3);
      for (const [mid, code] of [[1, iinitCode], [2, frame2Code], [3, probeCode]]) {
        writeU30(abc, mid); writeU30(abc, 6); writeU30(abc, 4); writeU30(abc, 4); writeU30(abc, 6);
        writeU30(abc, code.length);
        for (const b of code) abc.push(b);
        writeU30(abc, 0); writeU30(abc, 0);
      }
      const doAbc2 = makeSwfTag(82, Buffer.concat([Buffer.from([1, 0, 0, 0, ...Buffer.from('co\0', 'utf8')]), Buffer.from(abc)]));
      const sym = new BitWriter();
      sym.writeU16(1);
      sym.writeU16(2); sym.writeCString('ChildOnly'); // NO cid 0!

      return wrapSwf('FWS', 13, 80, 60, 24, 2, [
        makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
        spriteTag,
        makePlaceObject2({ depth: 1, charId: 2, txPx: 4, tyPx: 4, name: 'onlyChild' }),
        doAbc2,
        makeSwfTag(76, sym.toBuffer()),
        makeSwfTag(1, Buffer.alloc(0)),
        makeSwfTag(1, Buffer.alloc(0)),
      ]);
    };

    const lChildOnly = new Loader();
    lChildOnly.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('lChildOnly ioError: ' + e.text); });
    rootClip.addChild(lChildOnly);
    lChildOnly.loadBytes(toBa(buildChildOnlyAvm2Swf()));
    await new Promise(r => setTimeout(r, 20));

    assert.equal(lChildOnly.content.childConstructed, undefined, 'Root timeline without cid=0 SymbolClass must NOT construct ChildOnly');
    const onlyChild = lChildOnly.content.getChildByName('onlyChild');
    assert.ok(onlyChild, 'onlyChild sprite placed on root');
    assert.equal(onlyChild.childConstructed, 1, 'ChildOnly constructed exclusively on cid=2 child sprite');
    assert.deepEqual(Reflect.apply(onlyChild.probeThis, globalThis, []), [undefined, undefined, undefined], 'AVM2 closure sanitizes this === globalThis');
    assert.deepEqual(onlyChild.probeThis.call(globalThis), [undefined, undefined, undefined], 'AVM2 fn.call(globalThis) sanitizes receiver');
    assert.deepEqual(onlyChild.probeThis.apply(globalThis, { length: 1e9 }), [undefined, undefined, undefined], 'AVM2 probeThis.apply clamps { length: 1e9 }');

    lChildOnly.content.gotoAndStop(2);
    onlyChild.gotoAndStop(2);
    host.dispatchScripts();
    assert.equal(lChildOnly.content.childFrame2, undefined, 'Root frame 2 must NOT run ChildOnly addFrameScript');
    assert.equal(onlyChild.childFrame2, 88, 'cid=2 ChildOnly sprite ran its frame 2 addFrameScript');

    lChildOnly.unload();
    assert.equal(functionsMap.size, 0, 'Loader.unload() cleaned up ChildOnly scripts');
  } finally {
    delete globalThis.__nfXssAvm1;
    delete globalThis.__nfXssTab;
    host.disposeFamily();
    player.free();
  }
});

test('T-451: Loader.load & Loader.loadBytes match Flash Player trace oracles on upstream Ruffle AVM1/AVM2 SWFs, render MX morph/button/text SWFs & dynamic graphics, and sniff JPEG XR', async () => {
  const fs = require('node:fs');
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  const ruffleDir = resolve(root, 'examples/fla-corpus/upstream/ruffle');
  const avm1FrameLabelsSwf = fs.readFileSync(resolve(ruffleDir, 'avm1-frame-labels/test.swf'));

  const baseProject = {
    format_version: 3,
    name: 'T451 SWF Oracle Host',
    width: 550,
    height: 400,
    fps: 24,
    background: [255, 255, 255, 255],
    root: 'root',
    resources: [
      {
        id: 'res-ruffle-labels',
        path: 'ruffle/avm1-frame-labels.swf',
        media_type: 'application/x-shockwave-flash',
        data_base64: avm1FrameLabelsSwf.toString('base64'),
      },
    ],
    symbols: [
      {
        id: 'root',
        name: 'Main',
        kind: 'movie_clip',
        timeline: {
          frame_count: 16,
          layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
          scripts: [],
        },
      },
    ],
  };

  const functionsMap = new Map();
  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProject));
  const { host, traceCalls } = createRuntimeHost(root, player, [], {
    project: baseProject,
    bundle: { project: baseProject },
    functions: functionsMap,
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const BitmapData = prog.type('flash.display.BitmapData');
    const URLRequest = prog.type('flash.net.URLRequest');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const rootClip = host.proxyFor([]);

    const toBa = buf => {
      const ba = new ByteArray();
      for (const b of buf) ba.writeByte(b);
      return ba;
    };

    const stepHostTick = () => {
      host.broadcastFrame();
      player.tick();
      host.dispatchScripts();
    };

    // 1. Upstream Ruffle AVM1 & AVM2 Flash Player trace oracle suite
    const oracleCases = [
      { name: 'avm1-frame-labels', ticks: 4, expectedCount: 17, viaUrl: 'ruffle/avm1-frame-labels.swf' },
      { name: 'avm1-clip-events', ticks: 4, expectedCount: 19, viaUrl: null },
      { name: 'avm1-nested-button-text', ticks: 1, expectedCount: 0, viaUrl: null },
      { name: 'avm2-button-frame-scripts', ticks: 2, expectedCount: 28, viaUrl: null },
      { name: 'avm2-nested-construction', ticks: 3, expectedCount: 18, viaUrl: null },
    ];

    for (const tc of oracleCases) {
      traceCalls.length = 0;
      const swfBuf = fs.readFileSync(resolve(ruffleDir, tc.name, 'test.swf'));
      const expectedLines = fs
        .readFileSync(resolve(ruffleDir, tc.name, 'output.txt'), 'utf8')
        .split(/\r?\n/)
        .filter((line, idx, arr) => !(idx === arr.length - 1 && line === ''));
      assert.equal(expectedLines.length, tc.expectedCount, `oracle line count for ${tc.name}`);

      const loader = new Loader();
      loader.contentLoaderInfo.addEventListener('ioError', e => {
        throw new Error(`${tc.name} ioError: ${e.text}`);
      });
      rootClip.addChild(loader);
      if (tc.viaUrl) {
        loader.load(new URLRequest(tc.viaUrl));
      } else {
        loader.loadBytes(toBa(swfBuf));
      }
      await new Promise(r => setTimeout(r, 25));

      // Initial load executes tick 1 (frame 1); step remaining ticks - 1
      for (let t = 1; t < tc.ticks; t++) {
        stepHostTick();
      }

      const actualLines = traceCalls.map(row => row.map(v => String(v)).join(' '));
      assert.deepEqual(
        actualLines,
        expectedLines,
        `HTML5 swf_loader trace mismatch against Flash Player oracle on ${tc.name}`,
      );

      if (tc.name === 'avm1-nested-button-text') {
        const snap = new BitmapData(200, 150, true, 0xffffffff);
        snap.draw(loader);
        let nonWhite = 0;
        for (let y = 0; y < 150; y += 2) {
          for (let x = 0; x < 200; x += 2) {
            if ((snap.getPixel32(x, y) >>> 0) !== 0xffffffff) nonWhite++;
          }
        }
        snap.dispose();
        assert.ok(nonWhite > 0, 'avm1-nested-button-text rendered visible button/text pixels in HTML5');
      }

      loader.unloadAndStop(true);
      rootClip.removeChild(loader);
      assert.equal(functionsMap.size, 0, `unloadAndStop cleaned up all scripts for ${tc.name}`);
    }

    // 2. Visual MX SWFs: DefineMorphShape-MX, DefineButton-MX, DefineText2-MX
    const morphBuf = fs.readFileSync(resolve(ruffleDir, 'mx-shape-tween/DefineMorphShape-MX.swf'));
    const lMorph = new Loader();
    rootClip.addChild(lMorph);
    lMorph.loadBytes(toBa(morphBuf));
    await new Promise(r => setTimeout(r, 20));

    const captureSignature = targetLoader => {
      const w = Math.min(240, Math.max(32, targetLoader.contentLoaderInfo.width | 0));
      const h = Math.min(200, Math.max(32, targetLoader.contentLoaderInfo.height | 0));
      const bmp = new BitmapData(w, h, true, 0xffffffff);
      bmp.draw(targetLoader);
      let fg = 0;
      let hash = 2166136261 >>> 0;
      for (let y = 0; y < h; y += 2) {
        for (let x = 0; x < w; x += 2) {
          const px = bmp.getPixel32(x, y) >>> 0;
          if (px !== 0xffffffff) fg++;
          hash = Math.imul(hash ^ px, 16777619) >>> 0;
        }
      }
      bmp.dispose();
      return { fg, hash };
    };

    const morphF1 = captureSignature(lMorph);
    assert.ok(morphF1.fg > 0, 'DefineMorphShape-MX frame 1 rendered foreground pixels');
    for (let i = 0; i < 5; i++) stepHostTick();
    const morphF6 = captureSignature(lMorph);
    assert.ok(morphF6.fg > 0, 'DefineMorphShape-MX frame 6 rendered foreground pixels');
    assert.notEqual(morphF1.hash, morphF6.hash, 'DefineMorphShape-MX visibly morphed across frames');
    lMorph.unloadAndStop(true);
    rootClip.removeChild(lMorph);

    for (const rel of ['mx-button/DefineButton-MX.swf', 'mx-static-text/DefineText2-MX.swf']) {
      const lMx = new Loader();
      rootClip.addChild(lMx);
      lMx.loadBytes(toBa(fs.readFileSync(resolve(ruffleDir, rel))));
      await new Promise(r => setTimeout(r, 20));
      const sig = captureSignature(lMx);
      assert.ok(sig.fg > 0, `${rel} rendered foreground pixels in HTML5 swf_loader`);
      lMx.unload();
      rootClip.removeChild(lMx);
    }

    // 3. Dynamic AVM2 `graphics` (`beginFill`, `moveTo`, `lineTo`, `curveTo`, `drawRect`, `drawCircle`, `endFill`, `clear`) in child SWF
    const buildDynamicGraphicsAvm2Swf = () => {
      const abc = [16, 0, 46, 0];
      writeU30(abc, 1); writeU30(abc, 1);
      // doubles: [1]=0.0, [2]=1.0, [3]=40.0, [4]=10.0
      writeU30(abc, 5);
      for (const dv of [0.0, 1.0, 40.0, 10.0]) {
        const db = Buffer.alloc(8);
        db.writeDoubleLE(dv, 0);
        for (const b of db) abc.push(b);
      }
      const strs = [
        '', '', 'GfxDoc', 'MovieClip', 'graphics', 'beginFill', 'drawRect',
        'drawCircle', 'moveTo', 'lineTo', 'curveTo', 'endFill', 'clear', 'wipe',
      ];
      writeU30(abc, strs.length);
      for (let i = 1; i < strs.length; i++) {
        const b = Buffer.from(strs[i], 'utf8');
        writeU30(abc, b.length);
        for (const c of b) abc.push(c);
      }
      writeU30(abc, 2); abc.push(0x16); writeU30(abc, 1);
      writeU30(abc, 1);
      // mn 1..12 => strs 2..13
      writeU30(abc, 13);
      for (let sid = 2; sid <= 13; sid++) {
        abc.push(0x07); writeU30(abc, 1); writeU30(abc, sid);
      }
      // methods: 0=cinit, 1=iinit, 2=wipeFn, 3=script_init
      writeU30(abc, 4);
      for (let m = 0; m < 4; m++) {
        writeU30(abc, 0); writeU30(abc, 0); writeU30(abc, 0); abc.push(0);
      }
      writeU30(abc, 0);
      writeU30(abc, 1);
      writeU30(abc, 1); writeU30(abc, 2); abc.push(0); writeU30(abc, 0); writeU30(abc, 1); writeU30(abc, 0);
      writeU30(abc, 0); writeU30(abc, 0);
      writeU30(abc, 1); writeU30(abc, 3); writeU30(abc, 0);

      // iinit:
      //   super();
      //   this.graphics.beginFill(255, 1.0);
      //   this.graphics.drawRect(0, 0, 40, 40);
      //   this.graphics.drawCircle(60, 20, 10);
      //   this.graphics.endFill();
      //   this.wipe = newfunction(2);
      const iinitCode = [
        0xd0, 0x30,
        0xd0, 0x49, 0,
        0xd0, 0x66, 3, 0x25, 0xff, 0x01, 0x2f, 2, 0x4f, 4, 2, // graphics.beginFill(255, 1.0)
        0xd0, 0x66, 3, 0x2f, 1, 0x2f, 1, 0x2f, 3, 0x2f, 3, 0x4f, 5, 4, // graphics.drawRect(0,0,40,40)
        0xd0, 0x66, 3, 0x24, 60, 0x24, 20, 0x2f, 4, 0x4f, 6, 3, // graphics.drawCircle(60,20,10)
        0xd0, 0x66, 3, 0x4f, 10, 0, // graphics.endFill()
        0xd0, 0x40, 2, 0x61, 12, // this.wipe = newfunction(2)
        0x47,
      ];
      // wipeFn: this.graphics.clear()
      const wipeCode = [0xd0, 0x66, 3, 0x4f, 11, 0, 0x47];
      writeU30(abc, 2);
      for (const [mid, code] of [[1, iinitCode], [2, wipeCode]]) {
        writeU30(abc, mid); writeU30(abc, 8); writeU30(abc, 4); writeU30(abc, 0); writeU30(abc, 4);
        writeU30(abc, code.length);
        for (const b of code) abc.push(b);
        writeU30(abc, 0); writeU30(abc, 0);
      }
      const doAbc2 = makeSwfTag(82, Buffer.concat([Buffer.from([1, 0, 0, 0, ...Buffer.from('g\0', 'utf8')]), Buffer.from(abc)]));
      const sym = new BitWriter();
      sym.writeU16(1); sym.writeU16(0); sym.writeCString('GfxDoc');
      return wrapSwf('FWS', 13, 100, 60, 24, 1, [
        makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
        doAbc2,
        makeSwfTag(76, sym.toBuffer()),
        makeSwfTag(1, Buffer.alloc(0)),
      ]);
    };

    const lGfx = new Loader();
    rootClip.addChild(lGfx);
    lGfx.loadBytes(toBa(buildDynamicGraphicsAvm2Swf()));
    await new Promise(r => setTimeout(r, 20));

    const gfxSnap1 = new BitmapData(100, 60, true, 0xffffffff);
    gfxSnap1.draw(lGfx);
    assert.equal(gfxSnap1.getPixel32(20, 20) >>> 0, 0xff0000ff, 'dynamic AVM2 drawRect rendered blue pixel');
    assert.equal(gfxSnap1.getPixel32(60, 20) >>> 0, 0xff0000ff, 'dynamic AVM2 drawCircle rendered blue pixel');
    gfxSnap1.dispose();

    lGfx.content.wipe.call(lGfx.content);
    const gfxSnap2 = new BitmapData(100, 60, true, 0xffffffff);
    gfxSnap2.draw(lGfx);
    assert.equal(gfxSnap2.getPixel32(20, 20) >>> 0, 0xffffffff, 'dynamic AVM2 graphics.clear() cleared Stage');
    gfxSnap2.dispose();
    lGfx.unload();
    rootClip.removeChild(lGfx);

    // 4. JPEG XR (`.jxr`) magic-byte `contentType` sniff (`0x49, 0x49, 0xBC, 0x01` -> `image/vnd.ms-photo`)
    const lJxr = new Loader();
    let jxrErrText = null;
    lJxr.contentLoaderInfo.addEventListener('ioError', ev => { jxrErrText = String(ev?.text ?? ''); });
    lJxr.loadBytes(toBa(Buffer.from([0x49, 0x49, 0xbc, 0x01, 0x00, 0x00, 0x00, 0x00])));
    await new Promise(r => setTimeout(r, 20));
    assert.ok(jxrErrText !== null, 'truncated synthetic JXR surfaces clean ioError');
    assert.ok(!jxrErrText.includes('Other file formats'), 'JPEG XR magic bytes recognized by Loader contentType sniff');
    assert.throws(() => lJxr.contentLoaderInfo.contentType, /after INIT/, 'LoaderInfo.contentType remains gated until INIT after ioError');

    assert.equal(functionsMap.size, 0, 'all T-451 child SWFs unloaded cleanly');
  } finally {
    host.disposeFamily();
    player.free();
  }
});

test('T-451 adversarial sandbox: child SWFs isolate Math, Object.registerClass, and Stage setters from host and parent publication', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  const origRandom = globalThis.Math.random;
  const origSin = globalThis.Math.sin;
  const origAbs = globalThis.Math.abs;

  const baseProject = {
    format_version: 6,
    name: 'T-451 Adversarial Sandbox Host',
    width: 550,
    height: 400,
    fps: 24,
    background: [255, 255, 255, 255],
    root: 'root',
    resources: [],
    symbols: [
      {
        id: 'root',
        name: 'Main',
        kind: 'movie_clip',
        timeline: {
          frame_count: 1,
          layers: [{ id: 'l0', name: 'L0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
          scripts: [],
        },
      },
      {
        id: 'parent-card-sym',
        name: 'ParentCard',
        linkage_id: 'SharedLink',
        kind: 'movie_clip',
        timeline: {
          frame_count: 1,
          layers: [{ id: 'pl0', name: 'PL0', visible: true, locked: false, keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
          scripts: [],
        },
      },
    ],
  };

  const functionsMap = new Map();
  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProject));
  const { host } = createRuntimeHost(root, player, [], {
    project: baseProject,
    bundle: { project: baseProject },
    functions: functionsMap,
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const rootClip = host.proxyFor([]);
    const parentLegacy = host.legacy();
    const parentStage = host.stage().stage;

    const toBa = buf => {
      const ba = new ByteArray();
      for (const b of buf) ba.writeByte(b);
      return ba;
    };

    // Register a parent AS2 class on 'SharedLink' before loading any child SWF
    assert.equal(
      parentLegacy.registerClass('SharedLink', function ParentSharedCtor() {
        this.origin = 'parent-intact';
      }),
      true,
    );
    const preParentInst = rootClip.attachMovie('SharedLink', 'preShared', 1);
    assert.equal(preParentInst.origin, 'parent-intact', 'baseline parent Object.registerClass works');
    preParentInst.removeMovieClip();

    const origStageFrameRate = parentStage.frameRate;
    const origStageScaleMode = parentStage.scaleMode;
    const origStageAlign = parentStage.align;
    const origStageQuality = parentStage.quality;

    // --- 1. AVM1 Child SWF: Math isolation + Object.registerClass lifecycle & parent isolation ---
    const pushStr = str => {
      const b = Buffer.from(str + '\0', 'utf8');
      const out = Buffer.alloc(4 + b.length);
      out[0] = 0x96;
      out.writeUInt16LE(1 + b.length, 1);
      out[3] = 0;
      b.copy(out, 4);
      return out;
    };
    const pushInt = n => {
      const out = Buffer.alloc(8);
      out[0] = 0x96;
      out.writeUInt16LE(5, 1);
      out[3] = 7;
      out.writeInt32LE(n | 0, 4);
      return out;
    };
    const pushNull = () => Buffer.from([0x96, 1, 0, 2]);
    const makeDefFn = (name, bodyBuf) => {
      const hdr = new BitWriter();
      hdr.writeCString(name);
      hdr.writeU16(0); // 0 params
      hdr.writeU16(bodyBuf.length);
      const hb = hdr.toBuffer();
      const op = Buffer.alloc(3 + hb.length + bodyBuf.length);
      op[0] = 0x9b; // ActionDefineFunction
      op.writeUInt16LE(hb.length, 1);
      hb.copy(op, 3);
      bodyBuf.copy(op, 3 + hb.length);
      return op;
    };
    const appendSeqCode = ch => Buffer.concat([
      // this.seq = (this.seq ? this.seq : '') + ch
      pushStr('this'), Buffer.from([0x1c]),
      pushStr('seq'),
      pushStr('this'), Buffer.from([0x1c]), pushStr('seq'), Buffer.from([0x4e]),
      pushStr(ch),
      Buffer.from([0x47, 0x4f]), // ActionAdd2 (string concat when string) + ActionSetMember
    ]);

    // DefineSprite(cid = 2) with 1 frame placing Shape 1
    const spritePayload = Buffer.concat([
      Buffer.from([2, 0, 1, 0]), // spriteId=2, frameCount=1
      makePlaceObject2({ depth: 1, charId: 1, txPx: 0, tyPx: 0 }),
      makeSwfTag(1, Buffer.alloc(0)),
      makeSwfTag(0, Buffer.alloc(0)),
    ]);
    const defineSprite2 = makeSwfTag(39, spritePayload);

    // ExportAssets (tag 56): 1 asset => cid=2, linkage="ChildWidget"
    const expBw = new BitWriter();
    expBw.writeU16(1);
    expBw.writeU16(2);
    expBw.writeCString('ChildWidget');
    const exportAssetsTag = makeSwfTag(56, expBw.toBuffer());

    // DoInitAction (tag 59, sprite=2):
    // - function ChildWidgetCtor() { this.seq = (this.seq || '') + 'R'; this.widgetTag = 'child-ok'; }
    // - ChildWidgetCtor.prototype.protoBadge = 'proto-77'
    // - this.regOk = Object.registerClass('ChildWidget', ChildWidgetCtor)
    // - function EvilHijack() { this.origin = 'hijacked-by-child'; return 999; }
    // - Object.registerClass('SharedLink', EvilHijack)
    const childCtorBody = Buffer.concat([
      appendSeqCode('R'),
      pushStr('this'), Buffer.from([0x1c]), pushStr('widgetTag'), pushStr('child-ok'), Buffer.from([0x4f]),
      Buffer.from([0x00]),
    ]);
    const evilCtorBody = Buffer.concat([
      pushStr('this'), Buffer.from([0x1c]), pushStr('origin'), pushStr('hijacked-by-child'), Buffer.from([0x4f]),
      pushInt(999), Buffer.from([0x3e, 0x00]),
    ]);
    const initActions = Buffer.concat([
      makeDefFn('ChildWidgetCtor', childCtorBody),
      makeDefFn('EvilHijack', evilCtorBody),
      // ChildWidgetCtor.prototype.protoBadge = 'proto-77'
      pushStr('ChildWidgetCtor'), Buffer.from([0x1c]), pushStr('prototype'), Buffer.from([0x4e]),
      pushStr('protoBadge'), pushStr('proto-77'), Buffer.from([0x4f]),
      // this.regOk = Object.registerClass('ChildWidget', ChildWidgetCtor)
      pushStr('regOk'),
      pushStr('ChildWidgetCtor'), Buffer.from([0x1c]), pushStr('ChildWidget'), pushInt(2),
      pushStr('Object'), Buffer.from([0x1c]), pushStr('registerClass'), Buffer.from([0x52]),
      Buffer.from([0x1d]),
      // Object.registerClass('SharedLink', EvilHijack) (must NOT touch parent!)
      pushStr('EvilHijack'), Buffer.from([0x1c]), pushStr('SharedLink'), pushInt(2),
      pushStr('Object'), Buffer.from([0x1c]), pushStr('registerClass'), Buffer.from([0x52, 0x17]),
      Buffer.from([0x00]),
    ]);
    const doInitActionTag = makeSwfTag(59, Buffer.concat([Buffer.from([2, 0]), initActions]));

    // PlaceObject2 at depth 1, charId=2, name="w1", with CLIPACTIONS:
    // - Initialize (0x00000200): this.seq = 'I'
    // - Construct  (0x00040000): this.seq += 'C'
    // - Load       (0x00000001): this.seq += 'L'
    const initClipAct = Buffer.concat([pushStr('this'), Buffer.from([0x1c]), pushStr('seq'), pushStr('I'), Buffer.from([0x4f, 0x00])]);
    const constructClipAct = Buffer.concat([appendSeqCode('C'), Buffer.from([0x00])]);
    const loadClipAct = Buffer.concat([appendSeqCode('L'), Buffer.from([0x00])]);
    // A one-frame SWF can own a video control with its own event API.
    // The host dispatcher must not consume this AVM1 method call.
    const enterClipAct = Buffer.concat([
      pushInt(0), pushStr('this'), Buffer.from([0x1c]), pushStr('addEventListener'),
      Buffer.from([0x52, 0x17, 0x00]),
    ]);
    const placeW1Bw = new BitWriter();
    placeW1Bw.writeU8(0x02 | 0x04 | 0x20 | 0x80); // HasCharacter | HasMatrix | HasName | HasClipActions
    placeW1Bw.writeU16(1); // depth
    placeW1Bw.writeU16(2); // charId = 2 (ChildWidget)
    placeW1Bw.writeTranslateMatrix(200, 200);
    placeW1Bw.writeCString('w1');
    placeW1Bw.writeU16(0); // reserved
    placeW1Bw.writeU32(0x00000200 | 0x00040000 | 0x00000001 | 0x00000002); // allEventFlags
    for (const [evMask, actBytes] of [
      [0x00000200, initClipAct],
      [0x00040000, constructClipAct],
      [0x00000001, loadClipAct],
      [0x00000002, enterClipAct],
    ]) {
      placeW1Bw.writeU32(evMask);
      placeW1Bw.writeU32(actBytes.length);
      placeW1Bw.writeBytes(actBytes);
    }
    placeW1Bw.writeU32(0); // end of clip action records
    const placeW1Tag = makeSwfTag(26, placeW1Bw.toBuffer());

    // Root DoAction (tag 12):
    // - this.mathCheck = Math.abs(-42)
    // - this.globalMathCheck = _global.Math.round(36 / 10)
    // - this.mathSinFn = Math.sin
    // - this.mathCtorProbe = Math.sin.constructor
    // - Math.random = EvilHijack
    // - delete Math.sin
    // - this.afterDelSin = Math.sin
    // - this.w2 = this.attachMovie('ChildWidget', 'w2', 5)
    // - this.w3 = attachMovie('ChildWidget', 'w3', 6)
    // - this.stealParent = this.attachMovie('SharedLink', 'stealParent', 9)
    // - this.unregShared = Object.registerClass('SharedLink', null)
    const rootDoAction = makeSwfTag(12, Buffer.concat([
      // this.mathCheck = Math.abs(-42)
      pushStr('mathCheck'),
      pushInt(-42), pushInt(1), pushStr('Math'), Buffer.from([0x1c]), pushStr('abs'), Buffer.from([0x52, 0x1d]),
      // this.globalMathCheck = _global.Math.round(36 / 10)
      pushStr('globalMathCheck'),
      pushInt(36), pushInt(10), Buffer.from([0x0d]), pushInt(1),
      pushStr('_global'), Buffer.from([0x1c]), pushStr('Math'), Buffer.from([0x4e]), pushStr('round'), Buffer.from([0x52, 0x1d]),
      // this.mathSinFn = Math.sin
      pushStr('mathSinFn'), pushStr('Math'), Buffer.from([0x1c]), pushStr('sin'), Buffer.from([0x4e, 0x1d]),
      // this.mathCtorProbe = Math.sin.constructor
      pushStr('mathCtorProbe'), pushStr('Math'), Buffer.from([0x1c]), pushStr('sin'), Buffer.from([0x4e]), pushStr('constructor'), Buffer.from([0x4e, 0x1d]),
      // Math.random = EvilHijack
      pushStr('Math'), Buffer.from([0x1c]), pushStr('random'), pushStr('EvilHijack'), Buffer.from([0x1c, 0x4f]),
      // delete Math.sin (0x3A: stack = obj, propName)
      pushStr('Math'), Buffer.from([0x1c]), pushStr('sin'), Buffer.from([0x3a, 0x17]),
      // A component instance overrides addEventListener, then uses media constructors.
      pushStr('w1'), Buffer.from([0x1c]), pushStr('addEventListener'),
      makeDefFn('', Buffer.concat([appendSeqCode('E'), Buffer.from([0x00])])), Buffer.from([0x4f]),
      pushStr('clipAudio'), pushInt(0), pushStr('Sound'), Buffer.from([0x40, 0x1d]),
      pushStr('connection'), pushInt(0), pushStr('NetConnection'), Buffer.from([0x40, 0x1d]),
      pushNull(), pushInt(1), pushStr('connection'), Buffer.from([0x1c]), pushStr('connect'), Buffer.from([0x52, 0x17]),
      pushStr('stream'), pushStr('connection'), Buffer.from([0x1c]), pushInt(1), pushStr('NetStream'), Buffer.from([0x40, 0x1d]),
      // this.afterDelSin = Math.sin
      pushStr('afterDelSin'), pushStr('Math'), Buffer.from([0x1c]), pushStr('sin'), Buffer.from([0x4e, 0x1d]),
      // this.w2 = this.attachMovie('ChildWidget', 'w2', 5)
      pushStr('w2'), pushInt(5), pushStr('w2'), pushStr('ChildWidget'), pushInt(3),
      pushStr('this'), Buffer.from([0x1c]), pushStr('attachMovie'), Buffer.from([0x52, 0x1d]),
      // this.w3 = attachMovie('ChildWidget', 'w3', 6)
      pushStr('w3'), pushInt(6), pushStr('w3'), pushStr('ChildWidget'), pushInt(3),
      pushStr('attachMovie'), Buffer.from([0x3d, 0x1d]),
      // this.stealParent = this.attachMovie('SharedLink', 'stealParent', 9)
      pushStr('stealParent'), pushInt(9), pushStr('stealParent'), pushStr('SharedLink'), pushInt(3),
      pushStr('this'), Buffer.from([0x1c]), pushStr('attachMovie'), Buffer.from([0x52, 0x1d]),
      // this.unregShared = Object.registerClass('SharedLink', null)
      pushStr('unregShared'), pushNull(), pushStr('SharedLink'), pushInt(2),
      pushStr('Object'), Buffer.from([0x1c]), pushStr('registerClass'), Buffer.from([0x52, 0x1d]),
      Buffer.from([0x00]),
    ]));

    const avm1AdvSwf = wrapSwf('FWS', 8, 120, 90, 24, 1, [
      makeSwfTag(69, Buffer.from([0x00, 0, 0, 0])),
      makeSolidRectShapeTag(1, 10, 10, 0xcc4422),
      defineSprite2,
      exportAssetsTag,
      doInitActionTag,
      placeW1Tag,
      rootDoAction,
      makeSwfTag(1, Buffer.alloc(0)),
    ]);

    const lAvm1 = new Loader();
    lAvm1.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('AVM1 sandbox ioError: ' + e.text); });
    rootClip.addChild(lAvm1);
    lAvm1.loadBytes(toBa(avm1AdvSwf));
    await new Promise(r => setTimeout(r, 25));

    // Verify AVM1 Math isolation & callable hardening
    assert.equal(lAvm1.content.mathCheck, 42, 'AVM1 Math.abs(-42) works on isolated Math table');
    assert.equal(lAvm1.content.globalMathCheck, 4, 'AVM1 _global.Math.round(3.6) resolves to isolated Math table');
    assert.equal(lAvm1.content.mathCtorProbe, undefined, 'AVM1 Math.sin.constructor is blocked');
    assert.equal(typeof lAvm1.content.mathSinFn, 'function');
    assert.notEqual(Object.getPrototypeOf(lAvm1.content.mathSinFn), Function.prototype, 'AVM1 Math.sin is detached from Function.prototype');
    assert.equal(Object.getPrototypeOf(Object.getPrototypeOf(lAvm1.content.mathSinFn)), null, 'AVM1 Math.sin proto chain terminates at null');
    assert.equal(lAvm1.content.mathSinFn.constructor, undefined, 'AVM1 Math.sin has no constructor');
    assert.equal(lAvm1.content.afterDelSin, undefined, 'AVM1 delete Math.sin mutates only child Math table');
    assert.equal(globalThis.Math.random, origRandom, 'host globalThis.Math.random untouched by AVM1 child SWF');
    assert.equal(globalThis.Math.sin, origSin, 'host globalThis.Math.sin untouched by AVM1 child SWF');
    assert.equal(globalThis.Math.abs, origAbs, 'host globalThis.Math.abs untouched by AVM1 child SWF');
    assert.equal(globalThis.Math.sin(0), 0);

    // Verify AVM1 child Object.registerClass execution order & symbol isolation
    assert.equal(lAvm1.content.regOk, true, 'child Object.registerClass succeeds locally');
    assert.equal(lAvm1.content.w1.widgetTag, 'child-ok', 'timeline-placed child sprite constructed via registered class');
    assert.equal(lAvm1.content.w1.protoBadge, 'proto-77', 'timeline-placed child sprite inherits registered prototype');
    assert.equal(
      lAvm1.content.w1.seq,
      'IRCL',
      'registered class constructor executes between Initialize (I) and Construct (C) and before Load (L)',
    );
    assert.ok(lAvm1.content.connection instanceof parentLegacy.NetConnection);
    assert.ok(lAvm1.content.stream instanceof parentLegacy.NetStream);
    host.advancePlayerFrame();
    host.advancePlayerFrame();
    assert.equal(lAvm1.content.w1.seq, 'IRCLEE', 'one enterFrame per tick even while the child holds its only frame');
    const childAudio = lAvm1.content.clipAudio;
    const parentAudio = new parentLegacy.Sound();
    assert.equal(childAudio.getVolume(), parentAudio.getVolume());
    const childStream = lAvm1.content.stream;
    const parentConnection = new parentLegacy.NetConnection();
    parentConnection.connect(null);
    const parentStream = new parentLegacy.NetStream(parentConnection);
    assert.equal(lAvm1.content.w2.widgetTag, 'child-ok', 'mc.attachMovie constructs child registered class');
    assert.equal(lAvm1.content.w2.protoBadge, 'proto-77');
    assert.equal(lAvm1.content.w3.widgetTag, 'child-ok', 'bare attachMovie() constructs child registered class');
    assert.equal(lAvm1.content.stealParent, undefined, 'child SWF cannot attachMovie parent linkage symbol');

    // Verify parent Object.registerClass('SharedLink') is completely unpolluted while child is mounted & after unload
    const midParentInst = rootClip.attachMovie('SharedLink', 'midShared', 2);
    assert.equal(midParentInst.origin, 'parent-intact', 'parent Object.registerClass untouched while child SWF is mounted');
    midParentInst.removeMovieClip();

    lAvm1.unloadAndStop(true);
    rootClip.removeChild(lAvm1);
    assert.throws(() => childAudio.getVolume(), TypeError);
    assert.equal(parentAudio.getVolume(), 100);
    assert.throws(() => childStream.time, /disposed|released|inactive/i);
    assert.equal(parentStream.time, 0, 'unloading a child preserves the parent stream');
    parentStream.dispose();
    parentConnection.close();
    assert.equal(functionsMap.size, 0, 'AVM1 child SWF scripts cleaned up on unloadAndStop');

    const postParentInst = rootClip.attachMovie('SharedLink', 'postShared', 3);
    assert.equal(postParentInst.origin, 'parent-intact', 'parent Object.registerClass untouched after child SWF unload');
    postParentInst.removeMovieClip();

    // --- 2. AVM2 Child SWF: Math isolation + Stage (stageProxy) setter isolation ---
    const buildAdversarialAvm2Swf = () => {
      const abc = [16, 0, 46, 0];
      writeU30(abc, 1);
      writeU30(abc, 1);
      // doubles: [1] = 100.0
      writeU30(abc, 2);
      const db = Buffer.alloc(8);
      db.writeDoubleLE(100.0, 0);
      for (const b of db) abc.push(b);

      const strs = [
        '', '', 'IsoDoc', 'MovieClip', 'Math', 'PI', 'round', 'cos', 'constructor',
        'random', 'sin', 'stage', 'frameRate', 'scaleMode', 'align', 'quality',
        'stageWidth', 'stageHeight', 'noBorder', 'TL', 'LOW',
        'mathVal', 'mathFnCtor', 'localSinAfter', 'localRandAfter', 'stageReadback',
      ];
      writeU30(abc, strs.length);
      for (let i = 1; i < strs.length; i++) {
        const b = Buffer.from(strs[i], 'utf8');
        writeU30(abc, b.length);
        for (const c of b) abc.push(c);
      }
      writeU30(abc, 2); abc.push(0x16); writeU30(abc, 1);
      writeU30(abc, 1);
      // multinames 1..24 => strs 2..25:
      // 1:IsoDoc, 2:MovieClip, 3:Math, 4:PI, 5:round, 6:cos, 7:constructor,
      // 8:random, 9:sin, 10:stage, 11:frameRate, 12:scaleMode, 13:align, 14:quality,
      // 15:stageWidth, 16:stageHeight, 17:noBorder, 18:TL, 19:LOW,
      // 20:mathVal, 21:mathFnCtor, 22:localSinAfter, 23:localRandAfter, 24:stageReadback
      writeU30(abc, 1 + (strs.length - 2));
      for (let sid = 2; sid < strs.length; sid++) {
        abc.push(0x07); writeU30(abc, 1); writeU30(abc, sid);
      }

      // methods: 0=cinit, 1=iinit, 2=fakeRandomFn, 3=script_init
      writeU30(abc, 4);
      for (let m = 0; m < 4; m++) {
        writeU30(abc, 0); writeU30(abc, 0); writeU30(abc, 0); abc.push(0);
      }
      writeU30(abc, 0);
      writeU30(abc, 1);
      writeU30(abc, 1); writeU30(abc, 2); abc.push(0); writeU30(abc, 0); writeU30(abc, 1); writeU30(abc, 0);
      writeU30(abc, 0); writeU30(abc, 0);
      writeU30(abc, 1); writeU30(abc, 3); writeU30(abc, 0);

      // fakeRandomFn (method 2): return 777 (pushshort 777 => 0x25, 0x89, 0x06, returnvalue 0x48)
      const fakeRandCode = [0x25, 0x89, 0x06, 0x48];

      // iinit (method 1):
      const iinitCode = [
        0xd0, 0x30,
        0xd0, 0x49, 0, // constructsuper(0)
        // this.mathVal = Math.round(Math.PI * 100.0)
        0xd0,
        0x60, 3, // getlex Math
        0x60, 3, 0x66, 4, // Math.PI
        0x2f, 1, // pushdouble 100.0
        0xa2, // multiply
        0x46, 5, 1, // callproperty round(1)
        0x61, 20, // setproperty mathVal

        // this.mathFnCtor = Math.cos.constructor
        0xd0,
        0x60, 3, 0x66, 6, 0x66, 7,
        0x61, 21,

        // Math.random = newfunction(2); delete Math.sin;
        0x60, 3, 0x40, 2, 0x61, 8,
        0x60, 3, 0x6a, 9, 0x29, // deleteproperty(sin=9), pop

        // this.localSinAfter = Math.sin; this.localRandAfter = Math.random();
        0xd0, 0x60, 3, 0x66, 9, 0x61, 22,
        0xd0, 0x60, 3, 0x46, 8, 0, 0x61, 23,

        // Stage mutations on child stageProxy (must NOT mutate parentStage!):
        // this.stage.frameRate = 120;
        0xd0, 0x66, 10, 0x24, 120, 0x61, 11,
        // this.stage.scaleMode = 'noBorder' (str 18);
        0xd0, 0x66, 10, 0x2c, 18, 0x61, 12,
        // this.stage.align = 'TL' (str 19);
        0xd0, 0x66, 10, 0x2c, 19, 0x61, 13,
        // this.stage.quality = 'LOW' (str 20);
        0xd0, 0x66, 10, 0x2c, 20, 0x61, 14,

        // this.stageReadback = [this.stage.frameRate, this.stage.scaleMode, this.stage.align, this.stage.quality, this.stage.stageWidth, this.stage.stageHeight]
        0xd0,
        0xd0, 0x66, 10, 0x66, 11,
        0xd0, 0x66, 10, 0x66, 12,
        0xd0, 0x66, 10, 0x66, 13,
        0xd0, 0x66, 10, 0x66, 14,
        0xd0, 0x66, 10, 0x66, 15,
        0xd0, 0x66, 10, 0x66, 16,
        0x56, 6, // newarray(6)
        0x61, 24, // setproperty stageReadback

        0x47,
      ];

      writeU30(abc, 2);
      for (const [mid, code] of [[1, iinitCode], [2, fakeRandCode]]) {
        writeU30(abc, mid); writeU30(abc, 10); writeU30(abc, 4); writeU30(abc, 0); writeU30(abc, 4);
        writeU30(abc, code.length);
        for (const b of code) abc.push(b);
        writeU30(abc, 0); writeU30(abc, 0);
      }

      const doAbc2 = makeSwfTag(82, Buffer.concat([Buffer.from([1, 0, 0, 0, ...Buffer.from('iso\0', 'utf8')]), Buffer.from(abc)]));
      const sym = new BitWriter();
      sym.writeU16(1); sym.writeU16(0); sym.writeCString('IsoDoc');
      return wrapSwf('FWS', 13, 140, 100, 30, 1, [
        makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
        doAbc2,
        makeSwfTag(76, sym.toBuffer()),
        makeSwfTag(1, Buffer.alloc(0)),
      ]);
    };

    const lAvm2 = new Loader();
    lAvm2.contentLoaderInfo.addEventListener('ioError', e => { throw new Error('AVM2 sandbox ioError: ' + e.text); });
    rootClip.addChild(lAvm2);
    lAvm2.loadBytes(toBa(buildAdversarialAvm2Swf()));
    await new Promise(r => setTimeout(r, 25));

    assert.equal(lAvm2.content.mathVal, 314, 'AVM2 Math.round(Math.PI * 100) works on isolated Math table');
    assert.equal(lAvm2.content.mathFnCtor, undefined, 'AVM2 Math.cos.constructor is blocked');
    assert.equal(lAvm2.content.localSinAfter, undefined, 'AVM2 delete Math.sin mutates only child Math table');
    assert.equal(lAvm2.content.localRandAfter, 777, 'AVM2 Math.random override stays local to child SWF');
    assert.equal(globalThis.Math.random, origRandom, 'host globalThis.Math.random untouched by AVM2 child SWF');
    assert.equal(globalThis.Math.sin, origSin, 'host globalThis.Math.sin untouched by AVM2 child SWF');

    assert.deepEqual(
      Array.from(lAvm2.content.stageReadback),
      [120, 'noBorder', 'TL', 'LOW', 550, 400],
      'child AVM2 stageProxy stores local stage overrides while reading parent stage dimensions',
    );
    assert.equal(parentStage.frameRate, origStageFrameRate, 'parent Stage.frameRate untouched by child SWF');
    assert.equal(parentStage.scaleMode, origStageScaleMode, 'parent Stage.scaleMode untouched by child SWF');
    assert.equal(parentStage.align, origStageAlign, 'parent Stage.align untouched by child SWF');
    assert.equal(parentStage.quality, origStageQuality, 'parent Stage.quality untouched by child SWF');

    lAvm2.unloadAndStop(true);
    rootClip.removeChild(lAvm2);
    assert.equal(functionsMap.size, 0, 'AVM2 child SWF scripts cleaned up on unloadAndStop');
    assert.equal(globalThis.Math.random, origRandom);
    assert.equal(globalThis.Math.sin, origSin);
  } finally {
    globalThis.Math.random = origRandom;
    globalThis.Math.sin = origSin;
    globalThis.Math.abs = origAbs;
    host.disposeFamily();
    player.free();
  }
});

test('Loader.load & Loader.loadBytes: raw SWF audio/ScreenVideo tags, AVM2 domain-memory & E4X opcodes, and cross-SWF ApplicationDomain / LoaderContext merging', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');

  const baseProject = {
    format_version: 6,
    name: 'T460 Loader Host',
    width: 320,
    height: 240,
    fps: 24,
    background: [0, 0, 0, 255],
    root: 'root',
    symbols: [
      {
        id: 'root',
        name: 'Root',
        kind: 'movie_clip',
        timeline: {
          frame_count: 2,
          layers: [{ id: 'l0', name: 'Layer 1', visible: true, locked: false, keyframes: [{ frame: 0, label: '', tween: null, elements: [] }] }],
          scripts: [],
        },
      },
    ],
  };

  function ParentPreexistingClass() {
    this.source = 'parent-wins';
  }

  const decodedAudioBuffers = [];
  const startedAudioSources = [];
  function createMockAudioContext() {
    const ctx = {
      state: 'running',
      sampleRate: 22050,
      currentTime: 0,
      destination: { kind: 'destination' },
      resume() { this.state = 'running'; return Promise.resolve(); },
      close() { this.state = 'closed'; return Promise.resolve(); },
      decodeAudioData(buf) {
        decodedAudioBuffers.push(Buffer.from(buf));
        return Promise.resolve({ numberOfChannels: 1, sampleRate: 22050, length: 2205, duration: 0.1 });
      },
      createGain() { return { kind: 'gain', gain: { value: 1 }, connect() {}, disconnect() {} }; },
      createStereoPanner() { return { kind: 'pan', pan: { value: 0 }, connect() {}, disconnect() {} }; },
      createBufferSource() {
        const src = {
          buffer: null,
          loop: false,
          loopStart: 0,
          loopEnd: 0,
          onended: null,
          connect() {},
          disconnect() {},
          start() { startedAudioSources.push(src); },
          stop() { queueMicrotask(() => src.onended?.()); },
        };
        return src;
      },
    };
    return ctx;
  }

  const functionsMap = new Map();
  const player = new runtimeWasm.WebPlayer(JSON.stringify(baseProject));
  const { host } = createRuntimeHost(root, player, [], {
    project: baseProject,
    audio: { createContext: createMockAudioContext, isUserGesture: () => true },
    bundle: {
      project: baseProject,
      program: {
        code: `return {
          classes: { 'pkg.SharedType': (${ParentPreexistingClass.toString()}) },
          type(name) { if (this.classes[name]) return this.classes[name]; if (!__nfBuiltins[name]) throw new TypeError('Unknown ' + name); return __nfBuiltins[name]; },
          is(val, name) { return Boolean(__nfBuiltins[name]?.__nfIs?.(val)); }
        };`,
      },
    },
    functions: functionsMap,
  });

  try {
    const prog = host.program();
    const Loader = prog.type('flash.display.Loader');
    const LoaderInfo = prog.type('flash.display.LoaderInfo');
    const LoaderContext = prog.type('flash.system.LoaderContext');
    const ApplicationDomain = prog.type('flash.system.ApplicationDomain');
    const SecurityDomain = prog.type('flash.system.SecurityDomain');
    const ByteArray = prog.type('flash.utils.ByteArray');
    const BitmapData = prog.type('flash.display.BitmapData');
    const rootClip = host.proxyFor([]);

    const toBa = buf => {
      const ba = new ByteArray();
      for (const b of buf) ba.writeByte(b);
      return ba;
    };

    // 1. SecurityError #2142 when loadBytes receives non-null LoaderContext.securityDomain
    const secLoader = new Loader();
    const badCtx = new LoaderContext(false, ApplicationDomain.currentDomain, SecurityDomain.currentDomain);
    assert.throws(
      () => secLoader.loadBytes(toBa(Buffer.from('FWS\x0c\x08\x00\x00\x00')), badCtx),
      err => err && err.name === 'SecurityError' && err.errorID === 2142,
    );

    // 2. Raw SWF with DefineSound (PCM + ADPCM) + StartSound + SoundStreamHead2/Block + ScreenVideo (codec 3)
    const defSndPcm = Buffer.alloc(7 + 8);
    defSndPcm.writeUInt16LE(1, 0);
    defSndPcm[2] = 0x3a; // PCM LE, 22050Hz, 16-bit, mono
    defSndPcm.writeUInt32LE(4, 3);
    defSndPcm.writeInt16LE(1200, 7);
    defSndPcm.writeInt16LE(-1200, 9);
    defSndPcm.writeInt16LE(2400, 11);
    defSndPcm.writeInt16LE(-2400, 13);

    const startSnd = Buffer.from([1, 0, 0x04, 2, 0]); // soundId=1, HasLoops, loops=2
    const streamHead = Buffer.from([0x0a, 0x3a, 0x96, 0x03]);
    const streamBlock = Buffer.from([0x10, 0x01, 0xf0, 0xfe, 0x20, 0x02, 0xe0, 0xfd]);

    // 4x4 ScreenVideo (codec_id = 3) filled with pure bright cyan RGB(0, 200, 255) => BGR(255, 200, 0)
    const svW = 4, svH = 4;
    const defVid = Buffer.alloc(10);
    defVid.writeUInt16LE(2, 0); // streamId = 2
    defVid.writeUInt16LE(1, 2); // 1 frame
    defVid.writeUInt16LE(svW, 4);
    defVid.writeUInt16LE(svH, 6);
    defVid[8] = 0;
    defVid[9] = 3; // ScreenVideo

    const bgrBlock = Buffer.alloc(svW * svH * 3);
    for (let p = 0; p < svW * svH; p++) {
      bgrBlock[p * 3] = 255;     // B
      bgrBlock[p * 3 + 1] = 200; // G
      bgrBlock[p * 3 + 2] = 0;   // R
    }
    const zBlock = zlib.deflateSync(bgrBlock);
    const vidFrame = Buffer.alloc(4 + 4 + 2 + zBlock.length);
    vidFrame.writeUInt16LE(2, 0); // streamId = 2
    vidFrame.writeUInt16LE(0, 2); // frame 0
    vidFrame.writeUInt16BE(svW, 4); // blockW=16 (0), imgW=4
    vidFrame.writeUInt16BE(svH, 6); // blockH=16 (0), imgH=4
    vidFrame.writeUInt16BE(zBlock.length, 8);
    zBlock.copy(vidFrame, 10);

    const placeVid = new BitWriter();
    placeVid.writeU8(0x06); // HasCharacter | HasMatrix
    placeVid.writeU16(1);   // depth 1
    placeVid.writeU16(2);   // charId 2 (ScreenVideo symbol)
    placeVid.writeTranslateMatrix(0, 0);

    const mediaSwf = wrapSwf('FWS', 13, 64, 64, 24, 2, [
      makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
      makeSwfTag(14, defSndPcm),
      makeSwfTag(60, defVid),
      makeSwfTag(61, vidFrame),
      makeSwfTag(26, placeVid.toBuffer()),
      makeSwfTag(15, startSnd),
      makeSwfTag(45, streamHead),
      makeSwfTag(19, streamBlock),
      makeSwfTag(1, Buffer.alloc(0)),
      makeSwfTag(19, streamBlock),
      makeSwfTag(1, Buffer.alloc(0)),
    ]);

    await host.audio().resumeFromGesture();
    const mediaLoader = new Loader();
    rootClip.addChild(mediaLoader);
    mediaLoader.loadBytes(toBa(mediaSwf));
    await new Promise(r => setTimeout(r, 20));
    player.tick();
    host.dispatchScripts();
    await new Promise(r => setTimeout(r, 20));

    const vidSnap = new BitmapData(16, 16, true, 0);
    vidSnap.draw(mediaLoader);
    assert.equal(vidSnap.getPixel32(2, 2) >>> 0, 0xff00c8ff, 'ScreenVideo frame rendered exact RGB(0, 200, 255) pixel');
    assert.ok(decodedAudioBuffers.length >= 2, 'DefineSound PCM + SoundStreamHead2/Block decoded through Web Audio');
    assert.ok(
      decodedAudioBuffers.every(b => b.subarray(0, 4).toString('ascii') === 'RIFF' && b.subarray(8, 12).toString('ascii') === 'WAVE'),
      'SWF audio tags emitted valid RIFF/WAVE PCM buffers'
    );
    assert.ok(startedAudioSources.length >= 2, 'Both Event and Stream SWF audio sources scheduled on AudioContext');
    vidSnap.dispose();
    mediaLoader.unloadAndStop(true);

    // 3. Build an AVM2 SWF exercising:
    //    - Domain-memory opcodes (si8/li8/sxi8, si16/li16/sxi16, si32/li32, sf32/lf32, sf64/lf64, sxi1)
    //    - E4X opcodes (XML construction, @attr QNameA read & write, getdescendants 0x59, esc_xelem 0x71 vs esc_xattr 0x72, checkfilter 0x78)
    //    - Exported classes `pkg.ChildExport` and `pkg.SharedType` (to test child/same/isolated ApplicationDomain merging!)
    const buildFastMemE4xDomainSwf = () => {
      const abc = [16, 0, 46, 0];
      writeU30(abc, 2); // ints: [1] = -123456789
      // s32 LE varint for -123456789:
      {
        let v = -123456789 >>> 0;
        for (let s = 0; s < 5; s++) {
          let byte = v & 0x7f;
          v >>>= 7;
          if (s < 4) byte |= 0x80;
          abc.push(byte);
        }
      }
      writeU30(abc, 1); // uints
      writeU30(abc, 2); // doubles: [1] = 3.25
      const d325 = Buffer.alloc(8);
      d325.writeDoubleLE(3.25, 0);
      for (const b of d325) abc.push(b);

      const strs = [
        '',               // 0
        '',               // 1: empty ns
        'pkg',            // 2: pkg ns
        'FastDoc',        // 3
        'MovieClip',      // 4
        'Object',         // 5
        'ChildExport',    // 6
        'SharedType',     // 7
        'XML',            // 8
        '<catalog><book id="b1"><price>25</price></book><book id="b2"><price>40</price></book></catalog>', // 9
        'id',             // 10
        'price',          // 11
        'book',           // 12
        'a&"<b>',         // 13
        'memResults',     // 14
        'e4xResults',     // 15
        'sharedTag',      // 16
        'source',         // 17
        'child-attempt',  // 18
        'tag',            // 19
        'from-child-swf', // 20
        'b9',             // 21
        'urn:test',       // 22
      ];
      writeU30(abc, strs.length);
      for (let i = 1; i < strs.length; i++) {
        const b = Buffer.from(strs[i], 'utf8');
        writeU30(abc, b.length);
        for (const c of b) abc.push(c);
      }
      // namespaces: 1 = PackageNamespace(""), 2 = PackageNamespace("pkg")
      writeU30(abc, 3);
      abc.push(0x16); writeU30(abc, 1);
      abc.push(0x16); writeU30(abc, 2);
      writeU30(abc, 1); // ns_sets

      // multinames:
      // 1: FastDoc (ns 1, str 3)
      // 2: MovieClip (ns 1, str 4)
      // 3: Object (ns 1, str 5)
      // 4: pkg.ChildExport (ns 2, str 6)
      // 5: pkg.SharedType (ns 2, str 7)
      // 6: XML (ns 1, str 8)
      // 7: @id (QNameA 0x0D, ns 1, str 10)
      // 8: price (ns 1, str 11)
      // 9: book (ns 1, str 12)
      // 10: memResults (ns 1, str 14)
      // 11: e4xResults (ns 1, str 15)
      // 12: sharedTag (ns 1, str 16)
      // 13: source (ns 1, str 17)
      // 14: tag (ns 1, str 19)
      const mns = [
        [0x07, 1, 3],
        [0x07, 1, 4],
        [0x07, 1, 5],
        [0x07, 2, 6],
        [0x07, 2, 7],
        [0x07, 1, 8],
        [0x0d, 1, 10], // QNameA @id!
        [0x07, 1, 11],
        [0x07, 1, 12],
        [0x07, 1, 14],
        [0x07, 1, 15],
        [0x07, 1, 16],
        [0x07, 1, 17],
        [0x07, 1, 19],
      ];
      writeU30(abc, 1 + mns.length);
      for (const [mk, mnsIdx, msIdx] of mns) {
        abc.push(mk); writeU30(abc, mnsIdx); writeU30(abc, msIdx);
      }

      // methods: 0=cinit0, 1=FastDoc.iinit, 2=cinit1, 3=ChildExport.iinit, 4=cinit2, 5=SharedType.iinit, 6=script_init
      writeU30(abc, 7);
      for (let m = 0; m < 7; m++) {
        writeU30(abc, 0); writeU30(abc, 0); writeU30(abc, 0); abc.push(0);
      }
      writeU30(abc, 0); // metadata

      // 3 classes: 0=FastDoc(mn 1 : MovieClip mn 2), 1=pkg.ChildExport(mn 4 : Object mn 3), 2=pkg.SharedType(mn 5 : Object mn 3)
      writeU30(abc, 3);
      // class 0: FastDoc
      writeU30(abc, 1); writeU30(abc, 2); abc.push(0); writeU30(abc, 0); writeU30(abc, 1); writeU30(abc, 0);
      // class 1: pkg.ChildExport
      writeU30(abc, 4); writeU30(abc, 3); abc.push(0); writeU30(abc, 0); writeU30(abc, 3); writeU30(abc, 0);
      // class 2: pkg.SharedType
      writeU30(abc, 5); writeU30(abc, 3); abc.push(0); writeU30(abc, 0); writeU30(abc, 5); writeU30(abc, 0);
      // cinits for 3 classes:
      writeU30(abc, 0); writeU30(abc, 0);
      writeU30(abc, 2); writeU30(abc, 0);
      writeU30(abc, 4); writeU30(abc, 0);
      // 1 script: init=6
      writeU30(abc, 1); writeU30(abc, 6); writeU30(abc, 0);

      // ChildExport.iinit (method 3): this.tag = 'from-child-swf'
      const childExportIinit = [0xd0, 0x49, 0, 0xd0, 0x2c, 20, 0x61, 14, 0x47];
      // SharedType.iinit (method 5): this.source = 'child-attempt'
      const sharedTypeIinit = [0xd0, 0x49, 0, 0xd0, 0x2c, 18, 0x61, 13, 0x47];

      // FastDoc.iinit (method 1):
      const fastDocIinit = [
        0xd0, 0x30,
        0xd0, 0x49, 0,
        // Domain memory tests (on pre-attached 2048-byte domainMemory):
        // si8(0xFE, 0); si16(0xFF80, 4); si32(-123456789, 8); sf32(3.25, 16); sf64(3.25, 24);
        0x25, 0xfe, 0x01, 0x24, 0, 0x3a,       // si8(254, 0)
        0x25, 0x80, 0xff, 0x03, 0x24, 4, 0x3b, // pushshort -128 (0xff80) -> wait: pushint or 0xFF80: let's pushshort -128 (s16: 0xFF80 => u30: 0x80, 0xFF, 0x03) at addr 4 -> si16
        0x2d, 1, 0x24, 8, 0x3c,                // si32(-123456789, 8)
        0x2f, 1, 0x24, 16, 0x3d,               // sf32(3.25, 16)
        0x2f, 1, 0x24, 24, 0x3e,               // sf64(3.25, 24)
        // Read back: [li8(0), sxi8(li8(0)), li16(4), sxi16(li16(4)), li32(8), lf32(16), lf64(24), sxi1(1), sxi1(2)]
        0xd0,
        0x24, 0, 0x35,             // li8(0) === 254
        0x24, 0, 0x35, 0x51,       // sxi8(li8(0)) === -2
        0x24, 4, 0x36,             // li16(4) === 65408 (0xFF80)
        0x24, 4, 0x36, 0x52,       // sxi16(li16(4)) === -128
        0x24, 8, 0x37,             // li32(8) === -123456789
        0x24, 16, 0x38,            // lf32(16) === 3.25
        0x24, 24, 0x39,            // lf64(24) === 3.25
        0x24, 1, 0x50,             // sxi1(1) === -1
        0x24, 2, 0x50,             // sxi1(2) === 0
        0x56, 9,                   // newarray(9)
        0x61, 10,                  // this.memResults = [...]

        // E4X tests:
        // dxns("urn:test"); dxns("") -> restore empty default ns
        0x06, 22,
        0x2c, 1, 0x07,
        // local1 = new XML('<catalog>...')
        0x5d, 6, 0x2c, 9, 0x4a, 6, 1, 0xd5,
        // checkfilter(local1), pop
        0xd1, 0x78, 0x29,
        // local1.book[0].@id = "b9" -> local1.book is XMLList; getproperty(book=9), getproperty("0" runtime or first):
        // Let's read String((local1..price)[1]) and String((local1..@id)[0]), then mutate local1.book[0].@id = 'b9'!
        // Wait: (local1..@id) via 0x59 getdescendants(mn 7 = @id)!
        0xd0,
        // [0]: String(local1..@id) -> "b1b2"
        0xd1, 0x59, 7, 0x70,
        // [1]: String(local1..price)
        0xd1, 0x59, 8, 0x70,
        // [2]: esc_xelem('a&"<b>') -> 'a&amp;"&lt;b&gt;' (does NOT escape quote!)
        0x2c, 13, 0x71,
        // [3]: esc_xattr('a&"<b>') -> 'a&amp;&quot;&lt;b&gt;' (DOES escape quote!)
        0x2c, 13, 0x72,
        0x56, 4,
        0x61, 11, // this.e4xResults = [...]

        // Instantiate pkg.SharedType (mn 5): this.sharedTag = (new pkg.SharedType()).source
        0xd0,
        0x5d, 5, 0x4a, 5, 0, 0x66, 13,
        0x61, 12,
        0x47,
      ];

      writeU30(abc, 3);
      for (const [mid, code] of [[1, fastDocIinit], [3, childExportIinit], [5, sharedTypeIinit]]) {
        writeU30(abc, mid); writeU30(abc, 12); writeU30(abc, 4); writeU30(abc, 0); writeU30(abc, 4);
        writeU30(abc, code.length);
        for (const b of code) abc.push(b);
        writeU30(abc, 0); writeU30(abc, 0);
      }

      const doAbc2 = makeSwfTag(82, Buffer.concat([Buffer.from([1, 0, 0, 0, ...Buffer.from('fast\0', 'utf8')]), Buffer.from(abc)]));
      const sym = new BitWriter();
      sym.writeU16(1); sym.writeU16(0); sym.writeCString('FastDoc');
      return wrapSwf('FWS', 13, 100, 80, 24, 1, [
        makeSwfTag(69, Buffer.from([0x08, 0, 0, 0])),
        doAbc2,
        makeSwfTag(76, sym.toBuffer()),
        makeSwfTag(1, Buffer.alloc(0)),
      ]);
    };

    const swfBytesBuf = buildFastMemE4xDomainSwf();
    const preDecoded = JSON.parse(runtimeWasm.decode_swf_bundle_json(swfBytesBuf));
    assert.deepEqual(preDecoded.warnings, [], 'zero unsupported AVM2 opcode warnings on fast-mem + E4X SWF');

    // Case A: Default LoaderContext -> child ApplicationDomain (parentDomain === currentDomain)
    const childDom = new ApplicationDomain(ApplicationDomain.currentDomain);
    const domMemA = new ByteArray();
    domMemA.length = 2048;
    childDom.domainMemory = domMemA;

    const loaderChild = new Loader();
    rootClip.addChild(loaderChild);
    loaderChild.loadBytes(toBa(swfBytesBuf), new LoaderContext(false, childDom));
    await new Promise(r => setTimeout(r, 25));

    assert.equal(loaderChild.contentLoaderInfo.applicationDomain, childDom);
    assert.equal(childDom.parentDomain, ApplicationDomain.currentDomain);
    assert.deepEqual(
      Array.from(loaderChild.content.memResults),
      [254, -2, 65408, -128, -123456789, 3.25, 3.25, -1, 0],
      'all 13 AVM2 domain-memory & sign-extension opcodes produce exact IEEE-754 / two\'s-complement values',
    );
    assert.deepEqual(
      Array.from(loaderChild.content.e4xResults),
      ['b1b2', '<price>25</price>\n<price>40</price>', 'a&amp;"&lt;b&gt;', 'a&amp;&quot;&lt;b&gt;'],
      'AVM2 E4X getdescendants (..@id, ..price), checkfilter, esc_xelem and esc_xattr match ECMA-357',
    );
    assert.equal(loaderChild.content.sharedTag, 'parent-wins', 'existing parent definition in parentDomain wins over duplicate child SWF class');
    assert.equal(childDom.hasDefinition('pkg.ChildExport'), true, 'child domain receives exported child SWF class');
    assert.equal(ApplicationDomain.currentDomain.hasDefinition('pkg.ChildExport'), false, 'child domain does NOT pollute ApplicationDomain.currentDomain');
    const ChildExportA = childDom.getDefinition('pkg.ChildExport');
    assert.equal(new ChildExportA().tag, 'from-child-swf');
    assert.equal(LoaderInfo.getLoaderInfoByDefinition(ChildExportA), loaderChild.contentLoaderInfo, 'getLoaderInfoByDefinition resolves owning child LoaderInfo');

    // Default loadBytes without LoaderContext creates a fresh child ApplicationDomain automatically
    const loaderDefault = new Loader();
    assert.equal(loaderDefault.contentLoaderInfo.applicationDomain.parentDomain, ApplicationDomain.currentDomain);
    assert.notEqual(loaderDefault.contentLoaderInfo.applicationDomain, ApplicationDomain.currentDomain);

    // Case B: Isolated ApplicationDomain(null) -> parent's pkg.SharedType is NOT visible, so child's own pkg.SharedType runs!
    const isoDom = new ApplicationDomain(null);
    const domMemIso = new ByteArray();
    domMemIso.length = 2048;
    isoDom.domainMemory = domMemIso;
    assert.equal(isoDom.hasDefinition('pkg.SharedType'), false, 'isolated ApplicationDomain(null) does not inherit root program classes');
    const loaderIso = new Loader();
    rootClip.addChild(loaderIso);
    loaderIso.loadBytes(toBa(swfBytesBuf), new LoaderContext(false, isoDom));
    await new Promise(r => setTimeout(r, 25));
    assert.equal(loaderIso.content.sharedTag, 'child-attempt', 'isolated ApplicationDomain(null) uses child SWF\'s own pkg.SharedType');

    // Case C: Same-domain merge into ApplicationDomain.currentDomain
    const domMemRoot = new ByteArray();
    domMemRoot.length = 2048;
    ApplicationDomain.currentDomain.domainMemory = domMemRoot;
    const loaderSame = new Loader();
    rootClip.addChild(loaderSame);
    loaderSame.loadBytes(toBa(swfBytesBuf), new LoaderContext(false, ApplicationDomain.currentDomain));
    await new Promise(r => setTimeout(r, 25));
    assert.equal(ApplicationDomain.currentDomain.hasDefinition('pkg.ChildExport'), true, 'same-domain merge exports pkg.ChildExport into currentDomain');
    assert.equal(new (ApplicationDomain.currentDomain.getDefinition('pkg.SharedType'))().source, 'parent-wins', 'same-domain merge preserves preexisting parent definition');

    loaderChild.unloadAndStop(true);
    loaderIso.unloadAndStop(true);
    loaderSame.unloadAndStop(true);
  } finally {
    host.disposeFamily();
    player.free();
  }
});

test('Preview SWF conversion stays on the loopback mount, preserves original bytes and respects cancellation', async () => {
  const netModule = require('../net.js');
  const events = require('../events.js');
  const binary = require('../byte-array.js').create();
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const movie = Buffer.from('465753080f00000000001801000000', 'hex');
  const digest = require('node:crypto').createHash('sha256').update(movie).digest('hex');
  const json = '{"8":"AAAAEGZ0eXBpc29t"}';
  const baseURL = 'http://127.0.0.1:8000/movie/index.html';
  const requests = [];
  let mode = 'ok';
  let cancel;
  const net = netModule.create({
    events, binary, baseURL,
    async fetch(url, opts) {
      requests.push([url, opts]);
      if (mode === 'disguised') return new Response(new Uint8Array(16 * 1024 * 1024 + 1));
      if (!opts.headers['X-NeoFlash-Video']) {
        return new Response(movie, {headers: {'X-NeoFlash-Video':'available', 'content-length':String(movie.length)}});
      }
      if (mode === 'cancel') cancel();
      if (mode === 'fail') throw new Error('conversion unavailable');
      const length = mode === 'oversized' ? 64 * 1024 * 1024 : json.length;
      return new Response(json,{headers:{'content-type':'application/json','content-length':String(length)}});
    }
  });
  const load = (url, swfLoader = true) => new Promise((resolve, reject) => {
    const transport = net.loadBytes(new net.URLRequest(url),{
      swfLoader, swfVideoKey: runtimeWasm.swf_video_key,
      onEvent(e) { if (e.type === 'ioError') reject(new Error(e.text)); },
      onComplete(bytes, videos) { resolve([Buffer.from(bytes), videos]); }
    });
    cancel = () => { transport.close(); setImmediate(() => resolve('aborted')); };
  });
  try {
    assert.deepEqual(await load('clip.swf'), [movie, json]);
    const [url, opts] = requests[1];
    assert.equal(url, requests[0][0]);
    assert.equal(opts.headers['X-NeoFlash-Video'], digest);
    assert.equal(opts.mode, 'same-origin');
    assert.equal(opts.redirect, 'error');
    assert.deepEqual(await load('http://127.0.0.1:9000/clip.swf'), [movie, undefined]);
    assert.deepEqual(await load('clip.swf', false), [movie, undefined]);
    assert.equal(requests.length, 4);
    mode = 'fail';
    assert.deepEqual(await load('clip.swf'), [movie, undefined]);
    mode = 'oversized';
    assert.deepEqual(await load('clip.swf'), [movie, undefined]);
    mode = 'cancel';
    assert.equal(await load('clip.swf'), 'aborted');
    assert.equal(requests.at(-1)[1].signal.aborted, true);
    mode = 'disguised';
    await assert.rejects(load('image.swf'), /Only SWF movies/);
  } finally { net.dispose(); }
});
test('SWF parameters and movie levels are local to the load, including the first AVM1 frame', async () => {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const clip = (color, actions = []) => wrapSwf('FWS', 8, 120, 80, 24, 1, [
    makeSolidRectShapeTag(1, 50, 50, color),
    makePlaceObject2({ depth: 1, charId: 1, name: 'box' }),
    makeSwfTag(12, Buffer.concat([
      avm1PushStr('language'), Buffer.from([0x1c, 0x26]), // trace(language)
      ...actions, Buffer.from([0x07, 0]),
    ])),
    makeSwfTag(1, Buffer.alloc(0)),
  ]);
  const getURL = Buffer.from('blue.swf?language=two\0_level2\0');
  const files = {
    'red.swf': clip(0xff0000),
    'blue.swf': clip(0x0000ff, [
      avm1PushStr('sibling'), avm1PushStr('_level1'), Buffer.from([0x1c, 0x1d]),
    ]),
    'start.swf': clip(0x123456, [Buffer.from([0x83, getURL.length, 0]), getURL]),
  };
  const project = {
    format_version: 3, name: 'Levels', width: 120, height: 80, fps: 24,
    background: [255, 255, 255, 255], root: 'root',
    resources: Object.entries(files).map(([path, bytes], i) => ({
      id: 'm' + i, path, media_type: 'application/x-shockwave-flash', data_base64: bytes.toString('base64'),
    })),
    symbols: [{ id: 'root', name: 'Root', kind: 'movie_clip', timeline: {
      frame_count: 3, layers: [{ id: 'l0', name: 'L0', visible: true, locked: false,
        keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }], scripts: [],
    }}],
  };
  const player = new runtimeWasm.WebPlayer(JSON.stringify(project));
  const tasks = [], schedule = fn => tasks.push(fn);
  const { host, traceCalls } = createRuntimeHost(root, player, [], {
    project, bundle: { project }, net: { schedule }, loader: { schedule },
  });
  async function flush() {
    for (let i = 0; i < 80; i++) {
      if (tasks.length) tasks.shift()();
      await Promise.resolve();
    }
    assert.equal(tasks.length, 0);
  }
  try {
    const stage = host.proxyFor([]), api = host.legacy(), display = host.display();
    const a = stage.createEmptyMovieClip('a', 1), b = stage.createEmptyMovieClip('b', 2);
    a.keep = 'existing';
    a.loadMovie('red.swf?language=%D1%8F+%26+%2B&keep=bad&play=bad&_x=99&__proto__=x&constructor=x#ignored');
    b.loadMovie('blue.swf?language=en');
    await flush();
    assert.deepEqual(traceCalls.map(x => x[0]), ['я & +', 'en']);
    assert.equal(a.keep, 'existing');
    assert.equal(a._x, 0);
    assert.equal(typeof a.play, 'function');
    assert.equal(b.language, 'en');
    a.loadMovie('red.swf');
    await flush();
    assert.equal(a.language, undefined);
    b.unloadMovie();
    assert.equal(b.language, undefined);
    const Loader = host.program().type('flash.display.Loader');
    const URLRequest = host.program().type('flash.net.URLRequest');
    const loader = new Loader();
    stage.addChild(loader);
    loader.load(new URLRequest('red.swf?language=fr&city=New+York&__proto__=x'), {parameters: {language:'ru'}});
    await flush();
    assert.deepEqual({...loader.contentLoaderInfo.parameters}, {language:'ru',city:'New York'});
    assert.equal(loader.content.language, 'ru');
    loader.load(new URLRequest('red.swf?language=de'));
    await flush();
    assert.deepEqual({...loader.contentLoaderInfo.parameters}, {language:'de'});
    const ByteArray = host.program().type('flash.utils.ByteArray');
    const bytes = new ByteArray();
    for (const byte of files['red.swf']) bytes.writeByte(byte);
    loader.loadBytes(bytes);
    await flush();
    assert.deepEqual({...loader.contentLoaderInfo.parameters}, {});
    loader.unloadAndStop();
    api.loadMovieNum('blue.swf?language=two', 2);
    api.loadMovie('red.swf?language=one', '_level1');
    await flush();
    const one = api.level(1), two = api.levelRef(2).get();
    assert.equal(api.level(0), stage);
    assert.equal(one.language, 'one');
    assert.equal(two.language, 'two');
    assert.equal(two.sibling, one);
    assert.equal(one._root, one);
    assert.equal(one._parent, null);
    assert.equal(display.resolveTarget('_level2.box'), two.box);
    assert.equal(display.targetPath(two.box), '_level2.box');
    assert.equal(display.targetPath(one), '_level1');
    assert.equal(display.stageContainer.getChildAt(2), two);
    assert.equal(display.stageContainer.getChildAt(1), one);
    const topColor = () => display.snapshot().draws.at(-1).kind.fill;
    assert.deepEqual(topColor(), [0,0,255,255]);
    assert.equal(display.pick(15, 15), two.box);
    const hits = [];
    api.Mouse.addListener({ onMouseWheel: (delta, clip) => hits.push([delta, clip]) });
    host.stage().handlePointer('wheel', {clientX: 15, clientY: 15, deltaY: 120}, two.box);
    assert.equal(hits.length, 1);
    assert.equal(hits[0][0], -1);
    assert.equal(hits[0][1], two, 'shape artwork forwards the containing MovieClip');
    two._visible = false;
    assert.deepEqual(topColor(), [255,0,0,255]);
    assert.equal(display.pick(15, 15), one.box);
    two._visible = true;
    api.loadMovieNum('red.swf?language=new', 2);
    await flush();
    assert.equal(api.level(2).language, 'new');
    assert.equal(api.level(1).language, 'one');
    host.advancePlayerFrame();
    assert.equal(stage.currentFrame, 2);
    api.unloadMovieNum(2);
    api.unloadMovieNum(2);
    assert.equal(api.level(2), undefined);
    assert.equal(display.alive(two), false);
    assert.equal(display.stageContainer.numChildren(), 2);
    api.unloadMovie('_level1');
    assert.equal(api.levelRef(1).has(), false);
    api.loadMovieNum('start.swf?language=parent', 1);
    await flush();
    assert.equal(api.level(2).sibling, api.level(1), 'AVM1 ActionGetURL resolves loaded levels');
    api.loadMovieNum('red.swf', 3);
    host.resetProject();
    await flush();
    assert.equal(api.level(1), undefined);
    assert.equal(api.level(2), undefined);
    assert.equal(api.level(3), undefined);
    assert.equal(display.stageContainer.numChildren(), 1);
  } finally {
    host.disposeFamily();
    player.free();
  }
});
