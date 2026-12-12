const test = require('node:test');
const assert = require('node:assert/strict');
const {create} = require('../display.js');
const events = require('../events.js');

function menu({formatted = false, meter = false, field = {}, filtered = true, enabled = true, script = true, clipped = false, authored = false, name = ''} = {}) {
  const matrix = [1, 0, 0, 1, 0, 0], objects = [], hub = events.create();
  function add(owner, parent) {
    const object_ref = {id: String(objects.length + 1), generation: '1'};
    const node = {
      object_ref, owner, children: [], parent_ref: parent?.object_ref || null,
      effective_visible: true, on_stage: true, world: matrix, input: {},
    };
    parent?.children.push(object_ref);
    objects.push(node);
    return node;
  }
  const container = add('movie_clip');
  const button = add('button', container);
  button.button_hit_authoritative = true;
  button.button_hits = [{transform: matrix, kind: {type: 'rectangle', width: 40, height: 20, fill: [0, 0, 0, 255]}}];
  if (clipped) button.clip_ids = ['mask'];
  const caption = add('movie_clip', container);
  const wrapper = add(authored ? 'movie_clip' : 'graphic', caption);
  const label = add('text', formatted ? container : wrapper);
  label.text = {field_type: 'dynamic', selectable: true, text: 'Overview', revision: '1', box: {width: 80, height: 20}, ...field};
  if (authored) {
    wrapper.total_frames = 1;
    label.name = name;
    label.authored_path = ['caption', 'art', 'text'];
    label.kind = {type: 'text_box', text: 'Overview', format: {fieldOptions: {field_type: 'dynamic'}}};
  }
  if (formatted) label.kind.format.fieldOptions.format_runs = [{start: 0, end: 4}, {start: 4, end: 8}];
  if (meter) {
    wrapper.input = null;
    Object.assign(label, {
      owner: 'shape', input: null, text: null, authored_path: ['meter', 'bar', 'shape'],
      kind: {type: 'rectangle', width: 40, height: 20, fill: [255, 255, 255, 255]},
    });
  }
  const referenceOf = node => ({
    key: JSON.stringify(node.object_ref), lifetime: node.object_ref.generation, objectRef: node.object_ref,
  });
  const display = create({
    geometry: {}, referenceOf, proxyForRef: ref => objects.find(node => node.object_ref.id === ref.id),
    player: {
      runtime_snapshot_json: () => JSON.stringify({objects, draws: [{owner_ref: label.object_ref}]}),
      object_alive: () => true,
      object_movieclip_pointer: () => false,
      as2_input_command: () => JSON.stringify({enabled}),
    },
    isFilteredEditingTarget: target => filtered && target === label,
    hasPointerObserver: (target, types) => types.some(hub.methods(target).hasEventListener),
    clipsContain: () => false,
  });
  const log = [];
  if (script) {
    for (const event of ['rollOver', 'press', 'release']) {
      display.addLegacyEvent(button, 'button', event, null, function () {
        assert.equal(this, container);
        log.push(event);
      });
    }
  }
  return {display, button, caption, wrapper, label, hub, log};
}

test('a passive caption over an authored AS2 Hit area delivers one press and release to the button', () => {
  const {display, button, label, log} = menu();
  for (const type of ['mouseMove', 'mouseDown', 'mouseUp']) {
    const route = display.pickDetails(10, 10);
    assert.equal(route.owner, button);
    assert.equal(route.target, button);
    display.pointer(type, route.target);
  }
  assert.deepEqual(log, ['rollOver', 'press', 'release']);
  assert.equal(display.pick(60, 10), label, 'outside the button');
  assert.equal(display.pick(10, 10, button), label, 'drag exclusions still apply');
  const plain = menu({field: {selectable: false}, filtered: false});
  assert.equal(plain.display.pick(10, 10), plain.button);
});

test('selectable or editable text, links and input listeners retain the foreground route', () => {
  for (const options of [
    {filtered: false}, {field: {field_type: 'input'}}, {field: {format: {url: 'event:info'}}},
    {field: {format_runs: [{format: {url: 'asfunction:open'}}]}},
  ]) {
    const {display, label} = menu(options);
    assert.equal(display.pick(10, 10), label);
  }
  for (const target of ['label', 'caption']) {
    const m = menu();
    m.hub.methods(m[target]).addEventListener('click', () => {});
    assert.equal(m.display.pick(10, 10), m.label);
  }
  const {display, caption, label} = menu();
  display.setLegacyCallback(caption, 'onPress', () => {});
  assert.equal(display.pick(10, 10), label);
});

test('only untouched anonymous captions in a one-frame symbol can inherit the Hit button under selectable text', () => {
  const options = {authored: true, filtered: false};
  const {display, button} = menu(options);
  assert.equal(display.pick(10, 10), button);
  for (const change of [
    {name: 'details'}, {field: {revision: '2'}}, {field: {text: 'Updated'}},
    {field: {selection_begin: 0, selection_end: 1}}, {field: {as2_viewport: {active: true}}},
  ]) {
    const m = menu({...options, ...change});
    assert.equal(m.display.pick(10, 10), m.label);
  }
});

test('ordinary AS3 buttons, disabled buttons and masked hits cannot steal a label hit', () => {
  for (const options of [{script: false}, {enabled: false}, {clipped: true}]) {
    const {display, label, button, hub} = menu(options);
    hub.methods(button).addEventListener('click', () => {});
    assert.equal(display.pick(10, 10), label);
  }
});

test('transparent closed art is a hit surface for an enabled legacy handler only', () => {
  const shape = {type: 'rectangle', width: 40, height: 20, fill: [1, 1, 1, 0]};
  for (const enabled of [true, false]) {
    const m = menu({enabled, script: false});
    m.button.effective_visible = false;
    m.wrapper.input = null;
    Object.assign(m.label, {owner: 'shape', input: null, text: null, kind: shape});
    assert.equal(m.display.pick(10, 10), null);
    m.display.setLegacyCallback(m.caption, 'onPress', () => {});
    assert.equal(m.display.pick(10, 10), enabled ? m.caption : null);
    assert.equal(m.display.pick(55, 10), null);
    assert.equal(m.display.pick(10, 10, m.caption), null);
    assert.deepEqual(shape.fill, [1, 1, 1, 0]);
  }
});

test('transparent button Hit art uses geometry without changing the visible shape', () => {
  const {display, button} = menu();
  const hit = button.button_hits[0].kind;
  hit.fill[3] = 0;
  assert.equal(display.pick(10, 10), button);
  assert.equal(hit.fill[3], 0);
});

test('animated meter art over an AS2 Hit button passes clicks unless it has an input handler', () => {
  const {display, button, caption, hub, log} = menu({meter: true});
  for (const type of ['mouseMove', 'mouseDown', 'mouseUp']) {
    assert.equal(display.pick(10, 10), button);
    display.pointer(type, display.pick(10, 10));
  }
  assert.deepEqual(log, ['rollOver', 'press', 'release']);
  hub.methods(caption).addEventListener('mouseDown', () => {});
  assert.equal(display.pick(10, 10), caption);
});

test('a formatted static caption can sit directly above its sibling Hit area', () => {
  const options = {authored: true, formatted: true, filtered: false};
  const {display, button} = menu(options);
  assert.equal(display.pick(10, 10), button);
  for (const change of [{name: 'details'}, {field: {revision: '2'}}, {field: {field_type: 'input'}}]) {
    const m = menu({...options, ...change});
    assert.equal(m.display.pick(10, 10), m.label);
  }
});
