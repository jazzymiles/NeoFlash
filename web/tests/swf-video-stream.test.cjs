// Timeline playback through the real Loader/WebPlayer, without an HTML media
// element, external codecs, a pre-generated proxy or a raster per packet.
const assert = require('node:assert/strict');
const test = require('node:test');
const { resolve } = require('node:path');
const { deflateSync } = require('node:zlib');
const { setTimeout: delay } = require('node:timers/promises');

const u16 = n => [n & 255, (n >>> 8) & 255];
const u32 = n => [...u16(n), ...u16(n >>> 16)];
const tag = (code, payload = []) => Buffer.from([...u16((code << 6) | 63), ...u32(payload.length), ...payload]);
function movie(codec, width, height, packets, ratios) {
  const tags = [tag(60, [7, 0, ...u16(packets.length), ...u16(width), ...u16(height), 0, codec])];
  for (const [i, data] of packets.entries()) tags.push(tag(61, [7, 0, ...u16(i), ...data]));
  for (const [i, ratio] of ratios.entries()) {
    tags.push(tag(26, [...(i === 0 ? [0x12, 1, 0, 7, 0] : [0x11, 1, 0]), ...u16(ratio)]), tag(1));
  }
  const body = Buffer.concat([Buffer.from([8, 0, 0, 24, ...u16(ratios.length)]), ...tags, tag(0)]);
  return Buffer.concat([Buffer.from([70, 87, 83, 8, ...u32(body.length + 8)]), body]);
}

function screenPacket(rgb) {
  const block = rgb ? deflateSync(Buffer.alloc(256 * 256 * 3, Buffer.from(rgb).reverse())) : [];
  return [0xf1, 0, 0xf1, 0, ...u16(block.length).reverse(), ...block];
}

async function setup(t, bytes, path = null) {
  const { runtimeWasm } = await import('../../crates/neoflash-script/tests/rust-runtime-host.mjs');
  const { createRuntimeHost } = await import('../../crates/neoflash-script/tests/host-integration.mjs');
  const decoded = JSON.parse(runtimeWasm.decode_swf_bundle_json(bytes));
  assert.deepEqual(decoded.warnings, []);
  assert.deepEqual(decoded.project.resources.map(r => r.media_type), ['video/x-neoflash-swf']);
  const project = {
    format_version: 6, name: 'Playback', width: 320, height: 320, fps: 30,
    background: [255, 255, 255, 255], root: 'root', resources: [],
    symbols: [{ id: 'root', name: 'Host', kind: 'movie_clip', timeline: {
      frame_count: 1, scripts: [], layers: [{ id: 'l', name: 'L', visible: true, locked: false,
        keyframes: [{ frame: 0, elements: [], label: '', tween: null }] }],
    } }],
  };
  if (path) project.resources.push({
    id: 'clip', path, media_type: 'application/x-shockwave-flash', data_base64: bytes.toString('base64'),
  });
  const surfaces = [], diagnostics = [];
  const player = new runtimeWasm.WebPlayer(JSON.stringify(project));
  const { host } = createRuntimeHost(resolve(__dirname, '../..'), player, [], {
    project, bundle: { project }, functions: new Map(),
    video: {
      onDiagnostic: d => diagnostics.push(d),
      createCanvas(width, height) {
        const canvas = { width, height, updates: 0, getContext: () => ({
          createImageData: (w, h) => ({ data: new Uint8ClampedArray(w * h * 4) }),
          putImageData: image => { canvas.data = image.data; canvas.updates++; },
        }) };
        surfaces.push(canvas);
        return canvas;
      },
    },
  });
  const Loader = host.program().type('flash.display.Loader');
  const source = new (host.program().type('flash.utils.ByteArray'))();
  for (const b of bytes) source.writeByte(b);
  const loader = new Loader();
  host.proxyFor([]).addChild(loader);
  t.after(() => { if (loader.content) loader.unloadAndStop(); player.free(); });
  await new Promise((ok, fail) => {
    loader.contentLoaderInfo.addEventListener('complete', ok);
    loader.contentLoaderInfo.addEventListener('ioError', e => fail(new Error(e.text)));
    if (path) loader.load(new (host.program().type('flash.net.URLRequest'))(path));
    else loader.loadBytes(source);
  });
  const seek = n => { loader.content.gotoAndStop(n); host.dispatchScripts(); };
  const pixel = () => {
    const video = host.video();
    const snapshot = video.prepareSnapshot(JSON.parse(player.runtime_snapshot_json()));
    const view = snapshot.draws.find(d => d.kind.type === 'video_frame');
    assert.ok(view?.kind.alpha_bounds, 'the mounted Video placement has an active frame');
    let color;
    video.draw({ save() {}, restore() {}, drawImage(image) {
      const offset = (4 * image.width + 4) * 4;
      color = Array.from(image.data.slice(offset, offset + 4));
    } }, view.kind, view.owner_ref);
    return color;
  };
  return { host, loader, surfaces, diagnostics, seek, pixel };
}

async function until(predicate) {
  for (let i = 0; i < 100 && !predicate(); i++) await delay(5);
  assert.ok(predicate(), 'timed out waiting for SWF video');
}

test('17 MiB of ScreenVideo seeks through held blocks, rewinds, and cancels pending work on unload', async t => {
  const packets = Array(68).fill(screenPacket());
  packets[0] = screenPacket([255, 0, 0]);
  packets[32] = screenPacket([0, 255, 0]);
  packets[65] = screenPacket([0, 0, 255]);
  const { host, loader, surfaces, diagnostics, seek, pixel } =
    await setup(t, movie(3, 256, 256, packets, [0, 67, 33, 0]));
  assert.deepEqual(diagnostics, []);
  assert.deepEqual(pixel(), [255, 0, 0, 255]);
  seek(2);
  await until(() => surfaces[0].updates === 2);
  assert.deepEqual(pixel(), [0, 0, 255, 255]);
  seek(3);
  await until(() => surfaces[0].updates === 3);
  assert.deepEqual(pixel(), [0, 255, 0, 255]);
  seek(4);
  assert.deepEqual(pixel(), [255, 0, 0, 255]);
  assert.equal(surfaces.length, 1);
  seek(2);
  const before = surfaces[0].updates;
  loader.unloadAndStop();
  await delay(40);
  assert.equal(surfaces[0].updates, before);
  assert.equal(surfaces[0].width, 0, 'unload releases the retained surface');
  assert.equal(host.video().timelineSources().length, 0);
  assert.deepEqual(diagnostics, []);
});

test('long VP6A stream preserves partial alpha and reports a bad packet with stream identity', async t => {
  // Native VP6A colour/alpha reference from swf_loader/tests.rs.
  const color = [61,64,0,16,1,2,1,2,0,0,3,176,0,0,0,0,253,229,224,217,224,172,62,88,139,153,42,200,100,21,0,0,0,0,0];
  const alpha = [61,64,0,16,1,2,1,2,0,0,3,176,0,0,0,0,253,191,16,7,106,64,164,90,129,248,0,0,0,0];
  const packets = Array(230).fill([0, 0, color.length, ...color, ...alpha]);
  packets[229] = [0];
  const { pixel, seek, diagnostics, surfaces } =
    await setup(t, movie(5, 32, 16, packets, [0, 228, 229]), 'movies/alpha.swf');
  assert.deepEqual(pixel(), [206, 206, 206, 79]);
  seek(2);
  assert.deepEqual(pixel(), [206, 206, 206, 79]);
  assert.equal(surfaces.length, 1);
  seek(3);
  assert.equal(diagnostics.length, 1);
  assert.match(diagnostics[0].message, /movies\/alpha\.swf.*DefineVideoStream 7.*codec 5.*packet 229.*offline transcoding/);
});
