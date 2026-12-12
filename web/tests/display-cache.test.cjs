const test = require('node:test');
const assert = require('node:assert/strict');
const {create} = require('../display.js');

function movie(id, generation = '1') {
  const object_ref = {id, generation};
  return {
    ref: {key: JSON.stringify(object_ref), lifetime: generation},
    node: {object_ref, owner: 'movie_clip', name: id + '-' + generation, on_stage: true},
  };
}

function graph(...targets) {
  const reads = {snapshots: 0, alive: []};
  const pending = new Set(), retiring = new Set();
  const player = {
    runtime_snapshot_json() {
      reads.snapshots++;
      return JSON.stringify({objects: targets.map(t => t.node)});
    },
    object_alive(key) {
      reads.alive.push(key);
      return targets.some(t => t.ref.key === key);
    },
    stream_offsets_json() { return '[]'; },
    object_control() { return true; },
    object_input_update(key, state) {
      const flags = JSON.parse(state);
      targets.find(t => t.ref.key === key).node.input = {...flags, tab_enabled: flags.button_mode};
    },
    object_input_info(key) {
      return JSON.stringify(targets.find(t => t.ref.key === key).node.input);
    },
    object_set_visible(key, visible) {
      targets.find(t => t.ref.key === key).node.visible = visible;
      return true;
    },
    tick(...next) { targets = next; },
  };
  const display = create({
    player, geometry: {}, referenceOf: target => target.ref,
    isRetiringReference: key => pending.has(key), isRetiring: target => retiring.has(target),
  });
  return {player, display, reads, pending, retiring};
}

test('display pruning reuses current graph membership and checks each invalidated placement once', () => {
  const a = movie('a'), b = movie('b'), c = movie('c');
  const {player, display, reads} = graph(a, b);
  display.snapshot();
  player.stream_offsets_json();
  display.prune();
  assert.equal(display.alive(a), true);
  assert.deepEqual(reads.alive, []);
  player.tick(b, c);
  display.prune();
  assert.deepEqual(reads.alive, [a.ref.key, b.ref.key]);
  assert.equal(reads.snapshots, 1, 'pruning alone must not request a full frame');
  assert.equal(display.referenceAlive(c.ref.key), true);
  display.snapshot();
  assert.equal(display.alive(a), false);
  assert.equal(reads.alive.at(-1), a.ref.key, 'an index miss still consults the player');
});

test('EnterFrame mutations immediately retire old generations without losing pending unload callbacks', () => {
  const first = movie('first'), old = movie('child'), next = movie('child', '2');
  const {player, display, pending, retiring} = graph(first, old);
  const events = [];
  display.setLegacyCallback(first, 'onEnterFrame', () => {
    events.push('first');
    pending.add(old.ref.key);
    player.tick(first, next);
  });
  display.setLegacyCallback(old, 'onEnterFrame', () => events.push('stale'));
  display.setLegacyCallback(old, 'onUnload', () => events.push(display.descriptor(old).name));
  display.enterFrame();
  display.prune();
  assert.equal(display.descriptor(next).name, 'child-2');
  assert.equal(display.alive(old), false);
  retiring.add(old);
  display.lifecycle('removed_from_stage', old);
  assert.deepEqual(events, ['first', 'child-1']);
  retiring.clear();
  pending.clear();
  display.prune();
  assert.throws(() => display.descriptor(old), ReferenceError);
  assert.equal(display.descriptor(next).name, 'child-2');
});

test('legacy display paths retain separate owner metadata for each placement lifetime', () => {
  let lifetime = 1;
  const player = {
    lifetime_id() { return lifetime; },
    display_nodes_json() {
      return JSON.stringify([{path: ['child'], lifetime_id: lifetime, owner: lifetime === 1 ? 'movie_clip' : 'shape'}]);
    },
    tick() { lifetime++; },
  };
  const display = create({player, geometry: {}, referenceOf: target => target});
  const old = {key: '["child"]', lifetime: 1};
  assert.equal(display.ownerOf(old), 'movie_clip');
  player.tick();
  assert.equal(display.alive(old), false);
  assert.equal(display.ownerOf({...old, lifetime: 2}), 'shape');
});

test('snapshot deltas share immutable paths across movement and recover after stale or invalid packets', () => {
  const {PathCache, snapshotPathId} = require('../path.js');
  const target = movie('actor'), bases = [];
  const identity = [1, 0, 0, 1, 0, 0], moved = [1, 0, 0, 1, 40, 50];
  const kind = {type: 'path', commands: [{op: 'move_to', x: 0, y: 1}, {op: 'line_to', x: 10, y: 2}]};
  const full = {
    objects: [{...target.node, world: identity, local_matrix: identity, transform: {x: 0, y: 0}, kind}],
    draws: [{owner_ref: target.node.object_ref, transform: identity, kind}],
    clips: [], filter_groups: [], semantics: [],
  };
  const replacement = movie('actor', '2');
  const tint = {...kind, commands: [], stroke: [99, 0, 0, 255]};
  const packets = [
    {...full, token: 1},
    {...full, token: 2, base: 1, objects: [null], draws: [moved]},
    {...full, token: 3, base: 2, object_paths: [[0, 0]], draw_paths: [[0, 0]],
      objects: [{...replacement.node, kind: tint}, 0],
      draws: [{owner_ref: replacement.node.object_ref, kind: tint}, [0, identity]]},
    {...full, token: 3, base: 99, objects: [null]},
    {...full, token: 4, objects: [null]},
    {...full, token: 5},
    {...full, token: 6},
  ];
  let fallbacks = 0;
  const player = {
    runtime_snapshot_json() { fallbacks++; return JSON.stringify(full); },
    runtime_snapshot_delta_json(base) { bases.push(base); return JSON.stringify(packets.shift()); },
    object_set_property() { return true; },
    tick() {},
    reset() {},
  };
  const display = create({player, geometry: {}, referenceOf: t => t.ref});
  const first = display.snapshot();
  first.objects[0].name = 'host view';
  first.draws[0].clip_ids = ['extension mask'];
  const commands = first.draws[0].kind.commands;
  assert.ok(snapshotPathId(commands));
  assert.ok(Object.isFrozen(commands) && commands.every(Object.isFrozen));
  const paths = new PathCache({maxEntries: 1, pathFactory: () => ({})});
  const path = paths.get(commands);
  player.object_set_property(target.ref.key, 'x', 19);
  assert.equal(display.nodes()[0].transform.x, 19);
  const next = display.snapshot();
  assert.deepEqual(next.objects, full.objects, 'proxy writes never mutate the acknowledged baseline');
  assert.deepEqual(next.draws, [{...full.draws[0], transform: moved}]);
  assert.equal(next.draws[0].kind.commands, commands);
  assert.equal(paths.get(commands), path);
  paths.get([{op: 'close'}]);
  assert.notEqual(paths.get(commands), path, 'identity reuse obeys path eviction limits');
  player.tick();
  const shifted = display.snapshot();
  assert.deepEqual(shifted.objects[1], full.objects[0]);
  assert.deepEqual(shifted.draws[1], full.draws[0]);
  assert.equal(shifted.objects[0].object_ref.generation, '2');
  assert.equal(shifted.draws[0].kind.commands, commands);
  assert.deepEqual(shifted.draws[0].kind.stroke, tint.stroke);
  assert.equal(shifted.objects[0].kind.commands, first.objects[0].kind.commands);
  for (let i = 0; i < 3; i++) {
    player.tick();
    assert.deepEqual(display.snapshot(), full);
  }
  player.reset();
  assert.deepEqual(display.snapshot(), full);
  assert.equal(fallbacks, 2);
  assert.deepEqual(bases, [0, 1, 2, 3, 0, 0, 0]);
});

test('transport preserves display snapshots while timeline navigation invalidates them', () => {
  const target = movie('clock');
  const {player, display, reads} = graph(target);
  const scene = display.snapshot();
  for (const command of ['stop', 'play']) {
    assert.equal(player.object_control(target.ref.key, command, 0), true);
    assert.equal(display.snapshot(), scene);
  }
  assert.equal(reads.snapshots, 1);
  player.object_control(target.ref.key, 'goto_and_stop', 0);
  assert.notEqual(display.snapshot(), scene);
  assert.equal(reads.snapshots, 2);
});

test('repeated visibility writes preserve the node index until visibility changes', () => {
  const clip = movie('clip');
  clip.node.visible = false;
  const {player, display, reads} = graph(clip);
  const nodes = display.nodes();
  player.object_set_visible(clip.ref.key,false);
  assert.equal(display.nodes(),nodes);
  assert.equal(reads.snapshots,1);
  player.object_set_visible(clip.ref.key,true);
  assert.equal(display.descriptor(clip).visible,true);
  assert.equal(reads.snapshots,2);
});

test('mounting a set of input handlers preserves placement indexes and uses normalized input state', () => {
  const targets = Array.from({length: 24}, (_, i) => movie(String(i)));
  const {player, display, reads} = graph(...targets);
  display.snapshot();
  for (const clip of targets) {
    player.object_input_update(clip.ref.key, JSON.stringify({button_mode: true, tab_enabled: false}));
    assert.equal(display.descriptor(clip).input.tab_enabled, true);
  }
  assert.equal(reads.snapshots, 1);
  assert.equal(display.snapshot().objects[0].input.button_mode, true);
  assert.equal(reads.snapshots, 2, 'next full read refreshes semantics and artwork');
});
