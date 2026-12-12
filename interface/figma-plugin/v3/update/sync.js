// Incremental NF3.15 update. Inspect only the active NF3 pages, never rebuild the historical archive.
figma.skipInvisibleInstanceChildren=false;
figma.showUI(__html__,{width:440,height:370,themeColors:true,title:"NeoFlash 3.15"});
function status(message,ready){figma.ui.postMessage({type:'status',message,ready:!!ready});}
async function inspect(){
 const pages=figma.root.children;
 const atoms=pages.find(p=>p.name==='v3 · Atoms');
 if(!atoms || atoms.id!=='386:36') throw Error('Open the original NeoFlash Interface file on the design track.');
 await atoms.loadAsync();
 const components=atoms.findAllWithCriteria({types:['COMPONENT']});
 const icons=components.filter(c=>c.name.startsWith('NF2 Icon/'));
 const cursors=components.filter(c=>c.name.startsWith('NF2 Cursor/'));
 const cols=await figma.variables.getLocalVariableCollectionsAsync();
 const theme=cols.find(c=>c.name==='NF2 · Tokens');
 const variables=await figma.variables.getLocalVariablesAsync();
 const refs=pages.filter(p=>p.name.startsWith('v3 · ')&&/Normal|Compact|Classic Flash/.test(p.name));
 const summary=icons.length+' icons · '+cursors.length+' cursors · '+refs.length+' v3 pages';
 return {atoms,icons,cursors,cols,theme,variables,refs,summary};
}

const COVER31 = 'v3.15 · Icons & cursors';
const COLORS31 = [['Dark','dark'], ['Light','light'], ['Mid · Neutral Gray','mid_neutral_gray'], ['Dark · Graphite','dark_graphite']];
const DIMS31 = ['height/bottom-dock', 'pad/menu', 'radius/check', ...SIZES315];
const new31 = key => /^(12|16)\/(document|gap-h|gap-v)$/.test(key);
const page31 = name => figma.root.children.find(p => p.name === name);
const keys31 = Object.keys(NF31.icons);
const names31 = Array.from(new Set(keys31.map(k => k.split('/')[1]))).sort();
let serial31 = 0, pending31 = {}, busy31 = false;
function save31(path, data) {
  const id = ++serial31;
  return new Promise((ok, fail) => {
    pending31[id] = {ok, fail};
    figma.ui.postMessage({type:'save', path, data, id});
  });
}
function verify31() {
  preflight315();
  const missing = keys31.filter(k => !NF.icons[k] && !new31(k) && !k.startsWith('18/'));
  if (missing.length) throw Error('Unmatched masters: ' + missing.length + ' ' + missing.slice(0,8).join(', '));
  for (const key of DIMS31) V(key);
  for (const key in NF31.colors) if (key !== 'color/syntax/identifier') V(key);
  for (const pair of COLORS31) if (!NF.themeColl.modes.some(m => m.name === pair[0])) throw Error('Missing theme ' + pair[0]);
  for (const p of figma.root.children.filter(k => k.name.startsWith('v3.15 · '))) {
    if (p.getPluginData('track') !== 'nf31') throw Error('This page already exists outside this sync: ' + p.name);
  }
}
function create31(name) {
  const p = nfPage(name);
  p.setPluginData('track', 'nf31');
  return p;
}
function variables31(write) {
  const record = {};
  for (const key in NF31.colors) {
    if (!NF.v[key] && write) NF.v[key] = figma.variables.createVariable(key, NF.themeColl, 'COLOR');
    const v = V(key);
    record[key] = {};
    for (const [mode, slug] of COLORS31) {
      const id = NF.themeColl.modes.find(m => m.name === mode).modeId;
      if (write) v.setValueForMode(id, rawPaint(NF31.colors[key][slug]).color);
      const rgb = v.valuesByMode[id];
      record[key][slug] = '#' + [rgb.r,rgb.g,rgb.b].map(n => ('0'+Math.round(n*255).toString(16)).slice(-2)).join('');
    }
  }
  for (const key of DIMS31) {
    const v = V(key);
    record[key] = NF_DENSITIES.map((name,i) => {
      const id = NF.densColl.modes.find(m => m.name === name).modeId;
      if (write) v.setValueForMode(id, NF3_DENSITY[key][i]);
      return v.valuesByMode[id];
    });
  }
  return record;
}
function reink31(n) {
  const bindPaint = p => p.type === 'SOLID' ? figma.variables.setBoundVariableForPaint(p, 'color', V('color/text/secondary')) : p;
  for (const f of ['strokes', 'fills']) if (f in n && n[f] !== figma.mixed && n[f].length) n[f] = n[f].map(bindPaint);
  if ('children' in n) n.children.forEach(reink31);
}
function artwork31(c, svg, mono) {
  const temp = figma.createNodeFromSvg(svg);
  try {
    if (!temp.children.length || temp.width !== c.width || temp.height !== c.height) throw Error('Unexpected artwork size: ' + c.name);
    const old = c.children.slice();
    for (const k of temp.children.slice()) {
      if (mono) reink31(k);
      const x = k.x, y = k.y;
      c.appendChild(k); k.x = x; k.y = y;
      k.constraints = {horizontal:'SCALE', vertical:'SCALE'};
    }
    old.forEach(k => k.remove());
  } finally { temp.remove(); }
}
function place31(f, n, x, y) { f.appendChild(n); n.x=x; n.y=y; return n; }
function sheet31(page, title, sub, x, y, w, h, theme) {
  const f = place31(page, figma.createFrame(), x, y);
  f.name = title; f.resize(w, h); nfMode(f, theme || 'Dark', 'Normal');
  f.fills = fillOf('bg/panel');
  place31(f, txt('NEOFLASH    /    3.15', 'Overline','accent/default'), 32, 28);
  place31(f, txt(title,'Heading'), 32, 54);
  place31(f, txt(sub,'Body','text/secondary'), 32, 90);
  return f;
}
async function art31(state) {
  const p = state.atoms;
  await figma.setCurrentPageAsync(p);
  const title = 'Shelf / NF 3.15';
  const base = p.children.find(n => n.name === title) || sheet31(p, title, 'Document, spacing and 24 px cursor masters', 0,
    Math.max.apply(null, p.children.map(k => k.y+k.height))+180, 1184, 644);
  const map = {};
  for (const c of state.cursors) map[c.name.slice(11)] = c;
  const make = (name, label, size, i) => {
    const x = 32 + 226*(i%5), y = 138 + 54*Math.floor(i/5);
    const c = place31(base, figma.createComponent(), x, y+(24-size)/2);
    c.resize(size,size); c.fills=[]; c.name=name;
    place31(base,txt(label,'Mono Small','text/secondary'),x+34,y+4);
    return c;
  };
  let i=0;
  for (const key of keys31) {
    if (new31(key)) {
      if (!NF.icons[key]) NF.icons[key] = make('NF2 Icon/'+key,key,parseInt(key,10),i);
      i++;
    }
    if (NF31.icons[key]) artwork31(NF.icons[key], NF31.icons[key], true);
  }
  for (const key in NF31.cursors) {
    const c = map[key] || make('NF2 Cursor/'+key,key,24,i);
    c.description=NF31.cursors[key][1];
    artwork31(c,NF31.cursors[key][0],false); map[key]=c; i++;
  }
  return map;
}
async function index31(cursors) {
  const p = create31(COVER31);
  await figma.setCurrentPageAsync(p);
  if (p.getPluginData('index315')) return;
  const changed = Array.from(new Set(keys31.filter(k=>NF31.icons[k] && !k.startsWith('18/')).map(k=>k.split('/')[1])));
  const keys = ['tool-spray','tool-ink','tool-razor','tool-puppet','tool-bind','tool-3d-translate'];
  const featured = keys.concat(changed.filter(k => !keys.includes(k)).sort());
  function grid(list,title,sub,x,y,cols,step,theme) {
    const count=Math.ceil(list.length/cols);
    const existing=p.children.find(n=>n.name===title);
    const f=existing || sheet31(p,title,sub,x,y,64+cols*348,166+count*step,theme);
    if (existing) {
      // Preserve the board and existing masters when adding the fourth column.
      for (const n of existing.children) {
        if (n.type==='TEXT' && n.y===28) n.characters='NEOFLASH    /    3.15';
        if (n.type==='TEXT' && n.y===90) n.characters=sub;
        if (n.type==='TEXT' && n.y===122 && /^\d+$/.test(n.characters)) {
          const left=32+Math.floor((n.x-32)/348)*348;
          n.x=left+CENTRES315[GRIDS315.indexOf(Number(n.characters))]-7;
        }
        if (n.type==='INSTANCE' && n.y>=130) {
          const left=32+Math.floor((n.x-32)/348)*348;
          n.x=left+CENTRES315[GRIDS315.indexOf(n.width)]-n.width/2;
        }
      }
    }
    for(let i=0;i<cols;i++) {
      const left = 32+i*348;
      if (!existing) place31(f,txt('Master','Body Strong','text/secondary'),left,122);
      GRIDS315.forEach((size,k)=>{
        const x=left+CENTRES315[k]-7;
        if (!existing || (size===18 && !existing.children.some(n=>n.x===x && n.y===122)))
          place31(f,txt(size+'','Mono Small','text/secondary'),x,122);
      });
    }
    const occupied=new Set(f.children.filter(n=>n.type==='INSTANCE').map(n=>n.x+','+n.y));
    list.forEach((name,i)=>{
      const left=32+Math.floor(i/count)*348, top=150+(i%count)*step;
      if (!existing) place31(f,txt(name,'Mono Small','text/primary'),left,top+(step-16)/2);
      GRIDS315.forEach((size,k)=>{
        const c=NF.icons[size+'/'+name];
        const x=left+CENTRES315[k]-size/2, y=top+(step-size)/2;
        if (c && (!existing || (size===18 && !occupied.has(x+','+y)))) place31(f,c.createInstance(),x,y);
      });
    });
    return f;
  }
  const main=grid(featured,'Tools, commands and properties','39 revised symbols and 3 additions at their native sizes in pixels.',0,0,3,44,'Dark');
  const oldCursors=p.children.find(n=>n.name==='Cursors');
  const f=oldCursors || sheet31(p,'Cursors','39 pointers at 24 px with their active points in the component descriptions.',0,main.height+90,main.width,780,'Light');
  if (oldCursors) f.children[0].characters='NEOFLASH    /    3.15';
  else Object.keys(cursors).sort().forEach((name,i)=>{
    const x=32+348*Math.floor(i/13), y=138+47*(i%13);
    place31(f,txt(name,'Mono Small'),x,y+5);
    place31(f,cursors[name].createInstance(),x+212,y);
    place31(f,rect(36,36,'text/primary',{radius:6}),x+256,y-6);
    place31(f,cursors[name].createInstance(),x+262,y);
  });
  grid(names31,'Icon library','840 optical masters across 305 names. Empty slots have no master on that grid.',main.width+96,0,5,32,'Light');
  await nfFlush(); p.setPluginData('ready',main.id); p.setPluginData('index315','1');
}

const versionId31 = async title => {
  const result = await figma.saveVersionHistoryAsync(title, 'NeoFlash design system · editable references, icon masters and editor colours');
  return result && result.id || 'saved';
};
async function references31() {
  const concept = create31('v3.15 · Concept');
  if (!concept.getPluginData('ready')) {
    await nf3Concept(); await nfFlush();
    const atoms = NF.atomsPage;
    try {
      NF.atomsPage = concept;
      const matrix = await nf3AtomsMatrix(); await nfFlush();
      const f = concept.children.find(k=>k.id===matrix.id);
      f.x = Math.max.apply(null,concept.children.filter(k=>k!==f).map(k=>k.width+k.x))+180;
    } finally { NF.atomsPage = atoms; }
    concept.setPluginData('ready','yes');
  }
  const master = create31(NF_MASTER);
  const builders = [nf3BuildB,nf3BuildC,nf3BuildD,nf3BuildPropsA,nf3BuildPropsB,nf3BuildPanelsA,
    nf3BuildPanelsB,nf3BuildPanelsC,nf3BuildDialogsA,nf3BuildDialogsB,nf3BuildDialogsC,nf3BuildDialogsD,
    nf3BuildDialogsE,nf3BuildDialogsF,nf3BuildMenusA,nf3BuildMenusB,nf3BuildScreensA,nf3BuildScreensB];
  for (let i=Number(master.getPluginData('step'));i<builders.length;i++) {
    status('Building editor references · '+(i+1)+' / '+builders.length);
    await builders[i](); await nfFlush();
    master.setPluginData('step',String(i+1));
    await save31('checkpoint.json',JSON.stringify({master:master.id,step:i+1}));
  }
  const list = [page31(COVER31),concept];
  for (const d of NF_DENSITIES) for(const [t,l] of NF_THEMES) {
    const name = nfPageName(d,l);
    status('Applying modes · '+name);
    let p = page31(name);
    if (!p) {
      p = master.clone(); p.name = name;
      p.setPluginData('track','nf31');
    }
    await p.loadAsync();
    if (p!==master && !p.getPluginData('ready')) {
      nfMode(p,t,d);
      await figma.setCurrentPageAsync(p);
      if (d!=='Normal') nfArrange(p);
      p.setPluginData('ready','yes');
    }
    list.push(p);
    await save31('checkpoint.json',JSON.stringify({id:p.id,name:p.name,boards:p.children.length,mode:list.length-2}));
  }
  list.forEach((p,i) => figma.root.insertChild(i,p));
  return list;
}
// Apply the screen-specific adjustments after Figma resolves auto-layout in each mode.
function codeSample31(t) {
  const pattern = /\/\/.*|"[^"]*"|\b\d+(?:\.\d+)?\b|[a-zA-Z_]\w*/g;
  const line = t.characters;
  let m;
  while ((m = pattern.exec(line)) !== null) {
    const word = m[0], end = m.index + word.length;
    const token = word.startsWith('//') ? 'comment' : word[0] === '"' ? 'string'
      : /^\d/.test(word) ? 'number' : /^(import|var|new)$/.test(word) ? 'keyword'
      : line[end] === '(' ? 'function' : /[<>]/.test(line) ? (line[end] === '=' ? 'attr' : 'tag')
      : /^[A-Z]/.test(word) ? 'type' : 'identifier';
    t.setRangeFills(m.index,end,[paint('syntax/'+token)]);
  }
}
async function polish31(pages) {
  const cover = pages[0];
  if (cover.getPluginData('polished')) return;
  await figma.setCurrentPageAsync(NF.atomsPage);
  const shelf=NF.atomsPage.children.find(n=>n.name==='NF3 / Atoms');
  if (shelf) for(const key in NF31.notes) {
    const slot=shelf.children.find(n=>n.name==='Atom / '+key);
    if(!slot) continue;
    const note=slot.children[1];
    if(note.type==='TEXT') note.characters=NF31.notes[key];
    else slot.insertChild(1,txt(NF31.notes[key],'Small','text/tertiary',{w:1100}));
    if(key==='Switch') {
      const set=NF.atoms[key];
      const prop=Object.keys(set.componentPropertyDefinitions).find(k=>k.split('#')[0]==='Label');
      if(prop) set.editComponentProperty(prop,{defaultValue:'Snapping'});
    }
  }
  await nfFlush();
  for(const p of pages.slice(2)) {
    if(p.getPluginData('polished')) continue;
    status('Checking clipped tools and code samples · '+p.name);
    const main=p.children.find(n=>n.name==='Screen / Editor — main');
    const rail=main.findOne(n=>n.type==='FRAME' && n.name==='Panel / Tools — 1 column');
    if(rail) {
      const items=rail.children[1].children.slice(1,-1).reverse();
      for(const item of items) {
        if(rail.y+rail.height<=rail.parent.height-4) break;
        item.visible=false;
      }
    }
    const log=p.children.find(n=>n.name==='Panel / Output');
    const warning=log.findOne(n=>n.type==='TEXT' && n.characters.indexOf('Font "Inter Regular"')===0);
    if(warning) warning.characters=P2.LOG[2][2];
    for(const frame of p.children.filter(n=>n.name==='Panel / Actions'||n.name==='Screen / Editor — Actions')) {
      for(const line of frame.findAll(n=>n.type==='FRAME' && /^Line \d+$/.test(n.name))) {
        const sample=line.children[line.children.length-1];
        if(sample && sample.type==='TEXT' && sample.characters.length) codeSample31(sample);
      }
    }
    p.setPluginData('polished','1');
    await save31('checkpoint.json',JSON.stringify({name:p.name,rail:rail && [rail.y,rail.height,rail.parent.height]}));
  }
  cover.setPluginData('polished','1');
  cover.setPluginData('revision','');
}
// Update the ruler in existing editor boards without replacing those boards or
// touching the archive. One named history entry covers the complete set of modes.
const TIMELINE31 = 'frame-clearance-2';
function timelineBoards31(p) {
  return p.children.filter(n => n.type === 'FRAME' && (
    n.name === 'Panel / Timeline' || n.name === 'Panel / Timeline — frame views' ||
    (n.name.startsWith('Screen / Editor — ') && n.name !== 'Screen / Editor — Actions')));
}
async function timelines31(list) {
  const cover = list[0], records = [];
  const changed = cover.getPluginData('timeline') !== TIMELINE31;
  const pages = list.slice(2);
  if (pages.length !== 12) throw Error('Expected three densities and four themes');
  for (const p of pages) {
    await p.loadAsync();
    if (timelineBoards31(p).length !== 14) throw Error('Check Timeline boards on ' + p.name);
  }
  for (const p of pages) {
    const density = NF_DENSITIES.indexOf(p.name.split(' · ')[1]);
    const height = 24 + NF3_DENSITY['pad/menu'][density] + NF3_DENSITY['gap/control'][density];
    const boards = timelineBoards31(p);
    status('Timeline · ' + p.name + ' · ' + height + ' pt');
    if (changed) {
      await figma.setCurrentPageAsync(p);
      for (const b of boards) {
        if (b.getPluginData('timeline') === TIMELINE31) continue;
        S.upgradeTimeline(b);
        await nfFlush();
        b.setPluginData('timeline', TIMELINE31);
      }
    }
    const group = {page:p.id, name:p.name, height, boards:[]};
    for (const board of boards) {
      const rulers = board.findAll(n => n.type === 'FRAME' && n.name === 'Frame ruler'
        && n.children.some(c => c.name === 'Frame numbers') && n.children.some(c => c.name === 'Seconds'));
      const expected = board.name === 'Panel / Timeline — frame views' ? 9 : 1;
      const measurements = rulers.map(r => [r.id, r.height]);
      if (rulers.length !== expected || rulers.some(r => Math.abs(r.height-height) > 0.1)) {
        board.setPluginData('timeline','');
        throw Error(p.name+' · '+board.name+' expected '+expected+' × '+height+' pt, measured '+JSON.stringify(measurements));
      }
      for (const r of rulers) {
        if (r.parent.name !== 'Frame area') continue;
        const header = r.parent.parent.findOne(n => n.name === 'Layers header');
        if (!header || Math.abs(header.height - r.height) > 0.1) throw Error('Layer alignment · ' + p.name + ' · ' + board.name);
      }
      group.boards.push({id:board.id, rulers:measurements});
    }
    records.push(group);
    await save31('checkpoint.json',JSON.stringify(group));
  }
  return records;
}
async function version315(cover) {
  if (!cover.getPluginData('density315')) {
    status('Saving the NF 3.15 reference…');
    const revision = await figma.saveVersionHistoryAsync('NeoFlash · 3.15 · Classic Flash',
      'Classic Flash · 18 px optical icons, 24 pt tools, 20 pt controls, 18 pt rows and 13 pt checkboxes. All three profiles retain their type scale and Timeline clearance.');
    if (!revision || !revision.id) throw Error('Missing Figma history revision');
    cover.setPluginData('previous315',cover.getPluginData('revision') || cover.getPluginData('before'));
    cover.setPluginData('revision',revision.id);
    cover.setPluginData('density315','1');
    cover.setPluginData('timeline',TIMELINE31);
  }
}
const slug31 = s => s.toLowerCase().replace(/[^a-z0-9]+/g,'-').replace(/^-|-$/g,'');
const svg31 = {format:'SVG',svgOutlineText:true};
async function output31(list,cursors,cover,timelines,density) {
  const result = {name:figma.root.name, version:'3.15',before:cover.getPluginData('previous315'),density,
    revision:cover.getPluginData('revision'), timelines, variables:variables31(false), icons:{},cursors:{},pages:[],
    warnings:Array.from(new Set(NF.warn))};
  const jobs = [];
  for (const key of keys31) {
    const c=NF.icons[key]; result.icons[key]=c.id;
    jobs.push(['icons/'+key+'.svg',c,svg31]);
  }
  for(const key in cursors) {
    const c=cursors[key]; result.cursors[key]=[c.id,c.description];
    jobs.push(['cursors/'+key+'.svg',c,svg31]);
  }
  for(const p of list) {
    await p.loadAsync();
    const info={id:p.id,name:p.name,boards:[]};
    result.pages.push(info);
    for(const n of p.children) {
      if(n.type!=='FRAME') continue;
      const file=slug31(p.name)+'/'+slug31(n.name);
      info.boards.push({id:n.id,name:n.name,width:n.width,height:n.height,path:file});
      jobs.push([file+'.png',n,{format:'PNG',constraint:{type:'SCALE',value:1}}]);
      if(p===cover || p.name===NF_MASTER || p.name==='v3.15 · Concept') jobs.push([file+'.svg',n,svg31]);
    }
  }
  await save31('manifest.json',JSON.stringify(result,null,2));
  for(let i=0;i<jobs.length;i+=6) {
    status('Exporting '+(i+1)+' / '+jobs.length+' · '+jobs[i][0]);
    await Promise.all(jobs.slice(i,i+6).map(async job=>{
      const bytes=await job[1].exportAsync(job[2]);
      await save31(job[0],bytes);
    }));
  }
  await save31('index.json',JSON.stringify({revision:result.revision,files:jobs.map(j=>j[0])},null,2));
  status('NeoFlash 3.15 · '+list.length+' pages · '+jobs.length+' files\n'+cover.id+' · version '+result.revision+
    '\n'+result.warnings.length+' builder warnings\n'+result.warnings.slice(0,6).join(', '));
}
async function run31() {
  const state = await inspect();
  await nfInit(); verify31();
  await save31('source.json',JSON.stringify({name:figma.root.name,atoms:state.atoms.id}));
  await prepare315(state);
  let cover=page31(COVER31);
  if (!cover) {
    status('Saving the original version…');
    const before = await versionId31('NeoFlash · Before 3.15');
    cover = create31(COVER31); cover.setPluginData('before',before);
  }
  let cursors={};
  if (!cover.getPluginData('ready')) {
    status('Updating colour and density variables, icons and cursors…');
    variables31(true);
    cursors=await art31(state);

  } else {
    for(const c of state.cursors) cursors[c.name.slice(11)]=c;
  }
  await index31(cursors);
  if (Object.keys(cursors).length!==39) throw Error('Cursor count mismatch');
  await save31('components.json', JSON.stringify({original:cover.getPluginData('before'),
    cover:cover.id,icons:keys31.length,cursors:Object.keys(cursors).length,colors:variables31(false),
    master:page31(NF_MASTER) && page31(NF_MASTER).getPluginData('step')}));
  const list=await references31();
  await polish31(list);
  const timelines = await timelines31(list);
  const markers = await markers315(list);
  markers.forEach((g,i) => { timelines[i].markers = g.boards; });
  const density = await density315(list);
  await version315(cover);
  await markerVersion315(cover);
  const classic = page31('v3.15 · Classic Flash · Light');
  await figma.setCurrentPageAsync(classic);
  figma.viewport.scrollAndZoomIntoView([classic.children.find(n => n.name === 'Screen / Editor — main')]);
  await output31(list,cursors,cover,timelines,density);
}
function report31(e) {
  status(String(e)+'\n'+String(e && e.stack || '').slice(0,520));
}
figma.ui.onmessage = m => {
  if (m.type==='sync' && !busy31) {
    busy31=true;
    run31().catch(report31);
  } else if (pending31[m.id]) {
    const task = pending31[m.id]; delete pending31[m.id];
    if(m.type==='saved') task.ok(); else task.fail(Error('Local export: '+m.message));
  }
};
inspect().then(async state=>{
  await nfInit(); verify31();
  status(state.summary+'\n'+'Timeline keys · lower marker line · 16 boards per mode\nVerify 12 modes and export all boards'+'\nExport to localhost:8765',true);
}).catch(report31);
