// The glyphs share the centre of a shallow strip pinned to the bottom of the
// layer. The strip changes with density, independent of the frame width.
// A fixed-height Preview or Short row uses its own height in every profile.
const NF_MARKER_BAND = 'height/timeline-markers';
const nfMarkerInset = height => height <= 20 ? 6 : 9;
function nfMarkerVariable() {
  let v = NF.v[NF_MARKER_BAND];
  if (!v) {
    v = figma.variables.createVariable(NF_MARKER_BAND, NF.densColl, 'FLOAT');
    v.scopes = ['WIDTH_HEIGHT'];
    NF.v[NF_MARKER_BAND] = v;
  }
  NF_DENSITIES.forEach((name, i) => {
    const id = NF.densColl.modes.find(m => m.name === name).modeId;
    const value = 2 * nfMarkerInset(NF3_DENSITY['size/layer-row'][i]);
    if (v.valuesByMode[id] !== value) v.setValueForMode(id, value);
  });
  return v;
}

function nfFrameSpan(n) {
  return n.type === 'FRAME' && (n.name === 'Span' || n.name.startsWith('Span / ') || n.name === 'State frame');
}

// Shared by the factories and the in-place migration of existing Figma nodes.
// Only the key artwork moves into this strip. Preserve the frame, fill, span
// duration, thumbnails, waveforms, labels, selection and playhead.
function nfPlaceMarkers(span, pitch, fixedHeight) {
  const kids = span.children;
  if (kids.some(n => n.name === 'Marker line')) return span;
  const action = kids.find(n => n.name === 'Action keyframe');
  const circle = action ? action.children.find(n => n.type === 'ELLIPSE') : kids.find(n => n.type === 'ELLIPSE');
  const end = kids.find(n => n.type === 'RECTANGLE' && (n.name === 'Span end' || (span.name === 'Span' && n.height === 7)));
  const props = kids.filter(n => n.type === 'FRAME' && n.name === 'Keyframe');
  if (!circle && !end && !props.length) return span;
  const thumb = kids.find(n => n.name === 'Thumbnail');
  const tween = kids.find(n => n.name === 'Tween line' || n.name === 'Dashes' || (n.type === 'RECTANGLE' && n.height === 1));
  const tip = tween && kids.find(n => n.type === 'INSTANCE');
  const w = span.width;
  const line = row({ name: 'Marker line', w, h: fixedHeight ? 2 * nfMarkerInset(fixedHeight) : NF_MARKER_BAND });
  line.strokesIncludedInLayout = false;
  span.strokesIncludedInLayout = false;
  if (thumb) {
    abs(span, line, 0, span.height - line.height, { horizontal: 'MIN', vertical: 'MAX' });
  } else {
    span.counterAxisAlignItems = 'MAX';
    span.paddingTop = span.paddingBottom = span.paddingLeft = span.paddingRight = span.itemSpacing = 0;
    span.primaryAxisAlignItems = 'MIN';
    span.appendChild(line);
    if (!tween) {
      // Text and the frame flag belong at the top, beside the first cell.
      let x = pitch + 1;
      for (const n of kids.filter(n => n.type === 'TEXT' || n.type === 'INSTANCE')) {
        n.layoutPositioning = 'ABSOLUTE'; n.x = x; n.y = 1;
        x += n.width + 2;
      }
    }
  }
  let cursor = 0;
  function place(n, name, x) {
    if (x > cursor) line.appendChild(rect(x - cursor, 1, null, { name: 'Offset' }));
    n.name = name;
    line.appendChild(n);
    cursor = x + n.width;
  }
  if (circle) {
    const blank = circle.strokes.length > 0;
    circle.resize(6, 6);
    if (blank) { circle.strokeAlign = 'INSIDE'; circle.strokeWeight = 1.2; }
    if (action) {
      const a = action.children.find(n => n.type === 'TEXT');
      // This small annotation has its own line height. Keep the pending text
      // style assignment from restoring the full Mono Small line on flush.
      NF.pend = NF.pend.filter(pair => !pair[0].removed && pair[0].id !== a.id);
      a.name = 'Frame script';
      a.fontName = { family: 'Inter', style: 'Semi Bold' };
      a.fontSize = 9; a.lineHeight = { unit: 'PIXELS', value: 9 };
      abs(span, a, (pitch - a.width) / 2, 0, {horizontal:'MIN',vertical:'MIN'});
      action.resize(6, 6);
      action.primaryAxisSizingMode = action.counterAxisSizingMode = 'FIXED';
      circle.name = blank ? 'Blank keyframe' : 'Keyframe';
    }
    const kind = blank ? 'Blank keyframe' : 'Keyframe';
    place(action || circle, action ? (blank ? 'Blank action keyframe' : 'Action keyframe') : kind, (pitch - 6) / 2);
  }
  if (tween) {
    const dashed = tween.name === 'Dashes';
    const start = 11, last = w - 9;
    tween.layoutSizingHorizontal = 'FIXED';
    tween.resize(last - start - (tip ? 4 : 0), 1);
    place(tween, dashed ? 'Dashes' : 'Tween line', start);
    if (tip) {
      // The 12 px arrow master has 4 px of blank space on either side.
      const holder = row({ name:'Tween arrow', w:4, h:12, justify:'CENTER' }, [tip]);
      place(holder, 'Tween arrow', last - 4);
    }
  }
  props.forEach((key, i) => {
    // The rotated square has a 7 × 7 bounding box.
    const side = 7 / Math.sqrt(2);
    key.children[0].resize(side, side);
    key.resize(7, 7);
    const frame = Math.floor((i + 1) * (w / pitch) / (props.length + 1));
    place(key, 'Property keyframe', (frame + 0.5) * pitch - 3.5);
  });
  if (end) {
    end.resize(5, 8);
    place(end, 'Span end', w - pitch / 2 - 2.5);
  }
  for (const k of kids) if (k.name === 'Spacer') k.remove();
  return span;
}
