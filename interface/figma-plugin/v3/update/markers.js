// The three editor modes each include two more timeline boards than the numbered
// ruler pass: the button state timeline and the marker legend.
const MARKERS315 = 'lower-line-1';
function markerBoards315(page) {
  return page.children.filter(b => b.type === 'FRAME' && (
    b.name.startsWith('Panel / Timeline') || b.name.startsWith('Screen / Editor — ')))
    .filter(b => b.findOne(n => n.name === 'Frames' && n.type === 'FRAME' && n.children.some(nfFrameSpan)));
}
function markerRows315(board) {
  return board.findAll(n => n.type === 'FRAME' && n.name === 'Frames' && n.children.some(nfFrameSpan));
}
function markerPitch315(row) {
  const match = /^Frames (6|9|12|16|22)$/.exec(row.parent.name);
  return match ? Number(match[1]) : 12;
}
function measureMarkers315(board) {
  const entries = [];
  for (const frames of markerRows315(board)) {
    const row = frames.height, pitch = markerPitch315(frames), want = row - nfMarkerInset(row);
    for (const sp of frames.children.filter(nfFrameSpan)) {
      const strip = sp.children.find(n => n.name === 'Marker line');
      if (!strip) {
        if (sp.children.some(n => n.type === 'ELLIPSE' || n.name === 'Span end' || n.name === 'Keyframe'))
          throw Error('Unbound key in '+sp.id);
        continue;
      }
      for (const n of strip.children) {
        if (n.name === 'Offset') continue;
        const x = n.x + n.width / 2;
        const y = sp.y + strip.y + n.y + n.height / 2;
        const check = (ok,reason) => {
          if (!ok) throw Error(reason+' · '+board.name+' · '+n.name+' '+n.id+' (x '+x+', y '+y+', row '+row+', target '+want+')');
        };
        check(Math.abs(want-y)<.05 && y>row/2,'Marker baseline');
        const type = n.name;
        if (type.includes('keyframe') || type === 'Keyframe' || type === 'Span end') {
          const dims = type === 'Span end' ? [5,8] : type === 'Property keyframe' ? [7,7] : [6,6];
          check(Math.abs(n.width-dims[0])<.05 && Math.abs(n.height-dims[1])<.05,'Marker dimensions');
          check(Math.abs((x%pitch) - pitch/2)<.05,'Frame centre');
        }
        if (type.toLowerCase().includes('action')) {
          const a = sp.children.find(k => k.name === 'Frame script');
          const dot = n.children.find(k => k.type === 'ELLIPSE');
          check(a && a.y >= 0 && a.y+a.height <= want-3+.05 && dot && Math.abs(dot.y+dot.height/2-3)<.05, 'Frame script clearance');
        }
        entries.push([n.id,type,row,y,x,pitch,n.width,n.height]);
      }
    }
  }
  return {id:board.id,entries};
}
async function markers315(list) {
  const groups = [];
  nfMarkerVariable();
  for (const p of list.slice(2)) {
    status('Timeline markers · ' + p.name);
    await p.loadAsync();
    const boards = markerBoards315(p);
    if (boards.length !== 16) throw Error('Found '+boards.length+' Timeline boards on '+p.name);
    if (boards.some(b=>b.getPluginData('markers')!==MARKERS315)) {
      await figma.setCurrentPageAsync(p);
      for (const b of boards) {
        for (const frames of markerRows315(b)) {
          frames.strokesIncludedInLayout = false;
          const fixed = frames.height===14 || frames.height===40 ? frames.height : null;
          for (const sp of frames.children.filter(nfFrameSpan))
            nfPlaceMarkers(sp, markerPitch315(frames), fixed);
        }
      }
      await nfFlush();
    }
    const group = {page:p.id, name:p.name, boards:boards.map(measureMarkers315)};
    const count = group.boards.reduce((sum,b)=>sum+b.entries.length,0);
    if (count!==252) throw Error('Expected 252 glyphs and connectors on '+p.name+', found '+count);
    for (const b of boards) if (b.getPluginData('markers')!==MARKERS315) b.setPluginData('markers',MARKERS315);
    groups.push(group);
    await save31('checkpoint.json',JSON.stringify({name:p.name,markers:count}));
  }
  return groups;
}
async function markerVersion315(cover) {
  if (cover.getPluginData('markers') === MARKERS315) return;
  const revision = await figma.saveVersionHistoryAsync('NeoFlash · 3.15 · Timeline keys',
    'Lower marker line for keyframes, blank keys, scripts, diamonds, span ends and tween arrows across all 12 reference modes.');
  if (!revision || !revision.id) throw Error('Missing Figma history revision');
  cover.setPluginData('previous315',cover.getPluginData('revision'));
  cover.setPluginData('revision',revision.id);
  cover.setPluginData('markers',MARKERS315);
}
