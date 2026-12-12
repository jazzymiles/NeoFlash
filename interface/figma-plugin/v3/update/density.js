// Upgrade the owner's generated 3.1 reference in place. Keep every page, board,
// component and instance ID. The preceding named version remains in Figma history.
const LEGACY315 = 'v3.1 · ';
const PREFIX315 = 'v3.15 · ';
const GRIDS315 = [12,16,18,20];
const CENTRES315 = [217,251,285,319];
const SIZES315 = ['size/control','size/row','size/check','size/tool','size/icon-tool','size/layer-row','size/timeline-ruler'];

function preflight315() {
  const prior = figma.root.children.filter(p => p.name.startsWith(LEGACY315));
  for (const p of prior) {
    if (p.getPluginData('track') !== 'nf31' || page31(PREFIX315 + p.name.slice(LEGACY315.length)))
      throw Error('Conflicting design page: '+p.name);
  }
  if (!NF.atoms['Tool Button'] || (!NF.v['show/tool-16'] && !NF.v['show/tool-18']))
    throw Error('Missing tool button or density bindings');
  return prior;
}

async function prepare315(state) {
  const prior = preflight315();
  for (const p of prior) p.name = PREFIX315 + p.name.slice(LEGACY315.length);
  const cover = page31(COVER31);
  if (cover && cover.getPluginData('density315')) return;
  await figma.setCurrentPageAsync(state.atoms);
  const icons = keys31.filter(k => k.startsWith('18/'));
  const name = 'Shelf / NF 3.15 · 18 px';
  const shelf = state.atoms.children.find(n => n.name === name) || sheet31(state.atoms,name,
    'Classic Flash · optical masters for tool buttons and modifiers',0,
    Math.max.apply(null,state.atoms.children.map(k=>k.y+k.height))+180,1364,170+42*Math.ceil(icons.length/5));
  for (let i=0;i<icons.length;i++) {
    const key = icons[i];
    let c = NF.icons[key];
    if (!c) {
      const x=32+260*(i%5), y=138+42*Math.floor(i/5);
      c = place31(shelf,figma.createComponent(),x,y);
      c.name='NF2 Icon/'+key; c.resize(18,18); c.fills=[];
      place31(shelf,txt(key,'Mono Small','text/secondary'),x+30,y+3);
      NF.icons[key]=c;
    }
    if (!c.children.length) artwork31(c,NF31.icons[key],true);
  }
  const old = NF.v['show/tool-16'];
  if (old && !NF.v['show/tool-18']) {
    old.name='show/tool-18';
    NF.v[old.name]=old;
    delete NF.v['show/tool-16'];
  }
  const id = NF.densColl.modes.find(m => m.name === 'Classic Flash').modeId;
  for (const key of SIZES315) {
    const v=V(key), value=NF3_DENSITY[key][2];
    if (v.valuesByMode[id] !== value) v.setValueForMode(id,value);
  }
  const set = NF.atoms['Tool Button'];
  const oldKey = Object.keys(set.componentPropertyDefinitions).find(k => k.startsWith('Icon 16#'));
  const glyph = NF.icons['18/tool-select'];
  if (oldKey) set.editComponentProperty(oldKey,{name:'Icon 18',defaultValue:glyph.id});
  for (const variant of set.children) {
    const slot = variant.children.find(k=>k.name==='Icon 16'||k.name==='Icon 18');
    if (!slot) throw Error('Missing Classic icon slot: '+variant.id);
    slot.name='Icon 18';
    if ((await slot.getMainComponentAsync()).id !== glyph.id) slot.swapComponent(glyph);
    slot.resize(18,18);
    slot.setBoundVariable('visible',V('show/tool-18'));
    tint(slot,toolColor315(variant.variantProperties.State),glyph);
  }
  const note = state.atoms.findOne(n=>n.name==='Atom / Tool Button').children[1];
  if (note.type==='TEXT') note.characters=NF31.notes['Tool Button'];
  await nfFlush();
}

function toolColor315(state) {
  return state==='Selected' ? 'accent/default' : state==='Disabled' ? 'text/disabled' : 'text/secondary';
}

// Leave the Normal and Compact swap untouched. Derive the new Classic swap
// from that exact role, including Gradient Transform and the colour tools.
function upgradeTools315(root, lookup, write) {
  const icons=root.findAll(n=>n.type==='INSTANCE' && n.name==='Icon 20' && n.parent.type==='INSTANCE');
  let count=0;
  for (const icon20 of icons) {
    const tool=icon20.parent, props=tool.componentProperties;
    const find = name => Object.keys(props).find(k=>k.split('#')[0]===name);
    const large=find('Icon 20'), classic=find('Icon 18');
    if (!large || !classic) throw Error('Check tool properties '+tool.id+' '+Object.keys(props).join(','));
    const target=lookup.get(props[large].value);
    if (!target) throw Error('No matching Classic icon: '+props[large].value);
    if (write && props[classic].value!==target.id) {
      tool.setProperties({[classic]:target.id});
      const slot = tool.children.find(k=>k.name==='Icon 18');
      tint(slot,toolColor315(props.State.value),target);
    }
    if (tool.componentProperties[classic].value!==target.id) throw Error('Tool swap failed: '+tool.id);
    count++;
  }
  return count;
}

function readMatrix315(concept) {
  const samples = concept.findAll(n=>n.type==='FRAME' && n.name==='Specimen');
  return samples.map(sample=>{
    const row = sample.children.filter(n=>n.name==='Specimen row');
    const tool = row[1].children.find(n=>n.type==='INSTANCE' && n.children.some(c=>c.name==='Icon 20'));
    const glyph = tool.children.find(n=>n.type==='INSTANCE' && n.visible);
    const checkbox = row[5].findOne(n=>n.name==='Box');
    const item = sample.findOne(n=>n.name==='Check column').parent;
    const tree = sample.findOne(n=>n.name==='Tree').children[0];
    return {name:sample.parent.name, id:sample.id, button:row[0].children[0].height,
      field:row[2].children[0].height, list:tree.height, menu:item.height, check:checkbox.width,
      tool:tool.width, glyph:glyph.width, glyphHeight:glyph.height};
  });
}
async function density315(list) {
  const cover = list[0], concept=list[1], write=!cover.getPluginData('density315');
  const lookup = new Map(keys31.filter(k=>k.startsWith('20/')).map(k=>[NF.icons[k].id,NF.icons['18/'+k.slice(3)]]));
  const tools=[];
  for (const p of list.slice(1)) {
    await p.loadAsync();
    status('Validating tool masters · '+p.name);
    const count=upgradeTools315(p,lookup,write);
    tools.push({page:p.id,count});
    if (!count) throw Error('No tool instances: '+p.name);
    await save31('checkpoint.json',JSON.stringify({name:p.name,count}));
  }
  if (write) {
    const matrix = NF.atomsPage.children.find(n=>n.name==='NF3 / Atoms matrix');
    if (matrix) upgradeTools315(matrix,lookup,true);
    for (const principle of concept.findAll(n=>n.name==='Principles')) {
      const detail=principle.children[1];
      detail.children[0].characters='2. '+S.PRINCIPLES[1][0];
      detail.children[1].characters=S.PRINCIPLES[1][1];
    }
    await nfFlush();
  }
  await figma.setCurrentPageAsync(concept);
  const matrix=readMatrix315(concept);
  await save31('matrix.json',JSON.stringify({matrix,tools},null,2));
  if (matrix.length!==12) throw Error('Expected 12 component samples, found '+matrix.length);
  for (const sample of matrix) {
    const mode=NF_DENSITIES.indexOf(sample.name.split(' · ').pop());
    const sizes={button:'control',field:'control',list:'row',menu:'row',check:'check',tool:'tool',glyph:'icon-tool',glyphHeight:'icon-tool'};
    for (const k in sizes) {
      const wanted=NF3_DENSITY['size/'+sizes[k]][mode];
      if (Math.abs(sample[k]-wanted)>.1) throw Error(sample.name+' · '+k+' expected '+wanted+', measured '+sample[k]);
    }
  }
  return {matrix,tools};
}
