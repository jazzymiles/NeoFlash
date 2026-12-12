const assert=require('node:assert/strict');
const test=require('node:test');
const {PathCache,GradientRenderer,freezeSnapshotPath}=require('../path.js');
const segment=x=>[{op:'move_to',x,y:0},{op:'line_to',x:x+20,y:30}];
function cache(options={}){let calls=0;return {cache:new PathCache({...options,pathFactory:()=>({allocation:++calls})}),calls:()=>calls}}

test('path cache evicts by byte budget before entry limit',()=>{
  const sample=cache({maxKeyBytes:200,maxEntries:100});
  const first=sample.cache.get(segment(0));
  const second=sample.cache.get(segment(100));
  assert.equal(sample.cache.get(segment(100)),second);
  assert.notEqual(sample.cache.get(segment(0)),first);
  assert.equal(sample.calls(),3);
  assert.ok(sample.cache.keyBytes<=200);
});
test('oversized paths bypass retention without evicting useful cached geometry',()=>{
  const sample=cache({maxKeyBytes:200});
  const small=sample.cache.get(segment(0));
  const large=[{op:'move_to',x:0,y:0},...Array.from({length:20},(_,x)=>({op:'line_to',x,y:x}))];
  assert.notEqual(sample.cache.get(large),sample.cache.get(large));
  assert.equal(sample.cache.get(segment(0)),small);
  assert.equal(sample.calls(),3);
  assert.ok(sample.cache.keyBytes<=200);
});
test('entry limit remains independent of generous byte budget',()=>{
  const sample=cache({maxKeyBytes:10000,maxEntries:1});
  const first=sample.cache.get(segment(0));
  sample.cache.get(segment(100));
  assert.notEqual(sample.cache.get(segment(0)),first);
  assert.equal(sample.calls(),3);
});
test('zero budgets disable retention and invalid budgets are rejected',()=>{
  const sample=cache({maxKeyBytes:0});
  assert.notEqual(sample.cache.get(segment(0)),sample.cache.get(segment(0)));
  assert.equal(sample.cache.keyBytes,0);
  assert.throws(()=>cache({maxKeyBytes:NaN}),/budgets/);
});
test('GradientRenderer renders bitmap fills in repeat and clamped-edge modes',()=>{
  const ops=[];
  const makeContext=(canvas)=>({
    canvas,globalAlpha:1,globalCompositeOperation:'source-over',imageSmoothingEnabled:false,fillStyle:'#000',
    _m:[1,0,0,1,0,0],_stack:[],
    save(){this._stack.push({m:this._m.slice(),alpha:this.globalAlpha,comp:this.globalCompositeOperation,smooth:this.imageSmoothingEnabled});},
    restore(){const s=this._stack.pop();this._m=s.m;this.globalAlpha=s.alpha;this.globalCompositeOperation=s.comp;this.imageSmoothingEnabled=s.smooth;},
    getTransform(){const[a,b,c,d,e,f]=this._m;return{a,b,c,d,e,f};},
    setTransform(a,b,c,d,e,f){this._m=[a,b,c,d,e,f];},
    transform(a,b,c,d,e,f){const[a0,b0,c0,d0,e0,f0]=this._m;this._m=[a0*a+c0*b,b0*a+d0*b,a0*c+c0*d,b0*c+d0*d,a0*e+c0*f+e0,b0*e+d0*f+f0];},
    clearRect(){},fill(){ops.push({op:'fill'});},clip(){ops.push({op:'clip'});},
    createPattern(img,mode){ops.push({op:'pattern',mode,smooth:this.imageSmoothingEnabled});return{pattern:mode,img};},
    fillRect(x,y,w,h){ops.push({op:'fillRect',x,y,w,h,style:this.fillStyle});},
    drawImage(...args){ops.push({op:'drawImage',args,smooth:this.imageSmoothingEnabled});},
  });
  const createCanvas=(w=32,h=32)=>{const c={width:w,height:h};c.getContext=()=>makeContext(c);return c;};
  const renderer=new GradientRenderer({createCanvas});
  const record={canvas:{width:2,height:2},width:2,height:2,corners:[[255,0,0,255],[0,255,0,255],[0,0,255,255],[255,255,0,255]]};
  const bitmaps={paint:(paint,fn)=>fn(record)};
  const commands=[{op:'move_to',x:-4,y:-4},{op:'line_to',x:12,y:-4},{op:'line_to',x:12,y:12},{op:'line_to',x:-4,y:12},{op:'close'}];
  const dest=createCanvas(20,20).getContext('2d');
  renderer.draw(dest,{type:'gradient_path',commands,fill_rule:'nonzero',fill:[0,0,0,0],fill_gradient:null,
    fill_bitmap:{pixel_ref:{id:'1',generation:'1'},revision:1,width:2,height:2,alpha_bounds:{left:0,top:0,right:2,bottom:2},matrix:[1,0,0,1,0,0],repeat:true,smoothing:true},
    stroke:[0,0,0,0],stroke_gradient:null,stroke_width:0},{path:true},bitmaps);
  assert.ok(ops.some(o=>o.op==='pattern'&&o.mode==='repeat'&&o.smooth===true));
  ops.length=0;
  renderer.draw(dest,{type:'gradient_path',commands,fill_rule:'nonzero',fill:[0,0,0,0],fill_gradient:null,
    fill_bitmap:{pixel_ref:{id:'1',generation:'1'},revision:1,width:2,height:2,alpha_bounds:{left:0,top:0,right:2,bottom:2},matrix:[1,0,0,1,2,2],repeat:false,smoothing:false},
    stroke:[0,0,0,0],stroke_gradient:null,stroke_width:0},{path:true},bitmaps);
  assert.equal(ops.some(o=>o.op==='pattern'),false);
  assert.equal(ops.filter(o=>o.op==='drawImage').length,5,'clamped fill draws center + 4 stretched edge strips');
  assert.equal(ops.filter(o=>o.op==='fillRect').length,4,'clamped fill paints 4 corner quadrants');
});


test('mask clip table and filter cache preserve explicit alpha and nested revisions',()=>{
  const {clipTable}=require('../path.js'),{Renderer}=require('../filters.js');
  const source={commands:segment(0),matrix:[1,0,0,1,0,0],fill_rule:'nonzero'};
  const clips=[{id:'outer',components:[{...source,clip_ids:['inner']}]},{id:'inner',components:[source],alpha_components:[]}];
  const table=clipTable(clips,[{alpha_masks:[{clip_id:'inner',components:[{...source,alpha:1}]}]}]);
  assert.deepEqual(table.get('inner').components,[],'explicit empty soft mask beats legacy group metadata');
  const renderer=new Renderer({player:{filter_rgba(){},filter_padding(){}}});
  renderer.clipVersions({clips});const first=renderer.clips.get('outer').version;
  renderer.clipVersions({clips});assert.equal(renderer.clips.get('outer').version,first);
  clips[1].alpha_components=[{...source,alpha:0.5}];renderer.clipVersions({clips});
  assert.notEqual(renderer.clips.get('outer').version,first,'nested alpha changes invalidate an ancestor cached source');
  clips[1].alpha_components[0].clip_ids=['outer'];
  assert.throws(()=>renderer.clipVersions({clips}),/cyclic/);
});

test('inverted and luminance masks update clipTable, clipsContain and ClipRenderer',()=>{
  const {clipTable,clipsContain,ClipRenderer}=require('../path.js');
  const box=[{op:'move_to',x:0,y:0},{op:'line_to',x:40,y:0},{op:'line_to',x:40,y:40},{op:'line_to',x:0,y:40},{op:'close'}];
  const clips=[{
    id:'inv-luma',
    invert:true,
    components:[{commands:box,matrix:[1,0,0,1,0,0],fill_rule:'nonzero',clip_ids:[]}],
    alpha_components:[{commands:box,matrix:[1,0,0,1,0,0],fill_rule:'nonzero',alpha:0.7152,luminance:true,clip_ids:[]}],
  }];
  const table=clipTable(clips);
  const group=table.get('inv-luma');
  assert.equal(group.invert,true);
  assert.equal(group.components[0].luminance,true);
  const hitContext={
    save(){},restore(){},setTransform(){},
    isPointInPath(_path,x,y){return x>=0&&x<=40&&y>=0&&y<=40;},
  };
  const fakePaths={get:()=>({})};
  assert.equal(clipsContain(hitContext,['inv-luma'],table,20,20,fakePaths),false,'point inside inverted mask hole is excluded');
  assert.equal(clipsContain(hitContext,['inv-luma'],table,60,20,fakePaths),true,'point outside inverted mask hole is included');

  const compOps=[];
  const makeCtx=(canvas)=>({
    canvas,globalAlpha:1,globalCompositeOperation:'source-over',fillStyle:'#000',
    _m:[1,0,0,1,0,0],
    save(){},restore(){},
    getTransform(){const[a,b,c,d,e,f]=this._m;return{a,b,c,d,e,f};},
    setTransform(a,b,c,d,e,f){this._m=[a,b,c,d,e,f];},
    transform(){},clearRect(){},clip(){},
    fill(){compOps.push(this.globalCompositeOperation);},
    fillRect(){compOps.push(`fillRect:${this.globalCompositeOperation}`);},
    drawImage(){compOps.push(`drawImage:${this.globalCompositeOperation}`);},
  });
  const createCanvas=(w=64,h=64)=>{const c={width:w,height:h};c.getContext=()=>makeCtx(c);return c;};
  const clipRenderer=new ClipRenderer({createCanvas});
  const dest=createCanvas(64,64).getContext('2d');
  clipRenderer.draw(dest,{clip_ids:['inv-luma']},table,fakePaths,()=>compOps.push('target'));
  assert.ok(compOps.includes('fillRect:source-out'),'inverted mask flips alpha coverage via source-out');
  assert.ok(compOps.includes('drawImage:destination-in'),'masked target applies inverted mask via destination-in');
});

test('bitmap paint cache keeps hit bits and clamped corner colors within its byte budget', () => {
  const { create } = require('../bitmap.js');
  const bytes = new Uint8Array(9 * 2 * 4);
  bytes.set([10, 20, 30, 255], 0);
  bytes.set([40, 50, 60, 1], 8 * 4);
  bytes.set([70, 80, 90, 127], 17 * 4);
  let uploads = 0;
  const { cache } = create({
    player: { bitmap_pixels() { uploads++; return bytes; } },
    geometry: { Rectangle: class {} },
    createCanvas: () => ({ getContext: () => ({
      createImageData: () => ({ data: new Uint8ClampedArray(bytes.length) }), putImageData() {},
    }) }),
    maxCacheBytes: 92,
  });
  const paint = { pixel_ref: { id: '1', generation: '1' }, width: 9, height: 2, revision: '1' };
  assert.equal(cache.hit(paint, 8, 0), true);
  assert.equal(cache.hit(paint, 0, 1), false);
  assert.equal(cache.hit(paint, 8, 1), true);
  assert.deepEqual(cache.bounds(paint), { left: 0, top: 0, right: 9, bottom: 2 });
  cache.paint(paint, record => assert.deepEqual(record.corners.map(p => Array.from(p)), [
    [10, 20, 30, 255], [40, 50, 60, 1], [0, 0, 0, 0], [70, 80, 90, 127],
  ]));
  assert.equal(uploads, 1);
  assert.equal(cache.stats().bytes, 91);
});

test('GradientRenderer renders clipped bicubic patch and Gouraud triangle vector mesh fills', () => {
  const { paintVisible, paintAlpha } = require('../path.js');
  const accessibility = require('../accessibility.js');
  const mesh = {
    linear_rgb: true,
    patches: [{
      points: [
        [0, 0], [10, 0], [20, 0], [30, 0],
        [0, 10], [10, 10], [20, 10], [30, 10],
        [0, 20], [10, 20], [20, 20], [30, 20],
        [0, 30], [10, 30], [20, 30], [30, 30],
      ],
      colors: [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]],
    }],
    triangles: [{
      points: [[0, 0], [20, 0], [10, 20]],
      colors: [[255, 40, 60, 255], [40, 255, 80, 255], [60, 80, 255, 255]],
    }],
  };
  const commands = [{ op: 'move_to', x: 2, y: 2 }, { op: 'line_to', x: 28, y: 2 }, { op: 'line_to', x: 28, y: 28 }, { op: 'line_to', x: 2, y: 28 }, { op: 'close' }];
  const kind = { type: 'path', commands, fill_rule: 'nonzero', fill: [0, 0, 0, 0], fill_mesh: mesh, stroke: [0, 0, 0, 0], stroke_width: 0 };
  assert.equal(paintVisible(kind, 'fill'), true);
  assert.equal(paintAlpha(kind, 'fill', 15, 15), 1);

  const bounds = accessibility.itemBounds({
    alpha: 1,
    transform: [1, 0, 0, 1, 0, 0],
    mesh_fill: mesh,
    kind: { type: 'path', commands, fill_rule: 'nonzero', fill: [0, 0, 0, 0], stroke: [0, 0, 0, 0], stroke_width: 0 },
  }, () => 0);
  assert.deepEqual(bounds, { left: 2, top: 2, right: 28, bottom: 28 });

  let putPixels = null;
  let clipped = false;
  let drawn = null;
  const createCanvas = (w = 40, h = 40) => {
    const c = { width: w, height: h };
    c.getContext = () => ({
      canvas: c,
      _m: [1, 0, 0, 1, 0, 0],
      _stack: [],
      save() { this._stack.push(this._m.slice()); },
      restore() { this._m = this._stack.pop(); },
      getTransform() { const [a, b, cc, d, e, f] = this._m; return { a, b, c: cc, d, e, f }; },
      setTransform(a, b, cc, d, e, f) { this._m = [a, b, cc, d, e, f]; },
      clip() { clipped = true; },
      createImageData(iw, ih) { return { width: iw, height: ih, data: new Uint8ClampedArray(iw * ih * 4) }; },
      putImageData(img) { putPixels = img; },
      drawImage(src, x, y) { drawn = { w: src.width, h: src.height, x, y }; },
    });
    return c;
  };
  const renderer = new GradientRenderer({ createCanvas });
  const dest = createCanvas(40, 40).getContext('2d');
  renderer.draw(dest, kind, { path: true });
  assert.equal(clipped, true, 'mesh fill clips against exact Path2D silhouette');
  assert.ok(putPixels && putPixels.data.some((v, i) => i % 4 === 3 && v > 0), 'Gouraud ImageData buffer populated with smooth alpha');
  assert.ok(drawn && drawn.w > 0 && drawn.h > 0, 'Gouraud scratch canvas composited via drawImage through clip');

  // Overlapping translucent Gouraud triangle composites via Porter-Duff source-over without erasing base pixels:
  const overlapMesh = {
    patches: [],
    triangles: [
      { points: [[2, 2], [28, 2], [2, 28]], colors: [[255, 0, 0, 255], [255, 0, 0, 255], [255, 0, 0, 255]] },
      { points: [[2, 2], [28, 2], [2, 28]], colors: [[0, 0, 255, 128], [0, 0, 255, 128], [0, 0, 255, 128]] },
    ],
  };
  const overlapKind = { type: 'path', commands, fill_rule: 'nonzero', fill: [0, 0, 0, 0], fill_mesh: overlapMesh, stroke: [0, 0, 0, 0], stroke_width: 0 };
  renderer.draw(dest, overlapKind, { path: true });
  const centerIdx = (8 * putPixels.width + 8) * 4;
  assert.equal(putPixels.data[centerIdx + 3], 255, 'opaque base + 50% overlay keeps alpha 255');
  assert.ok(putPixels.data[centerIdx] > 100 && putPixels.data[centerIdx + 2] > 100, 'red base and blue translucent overlay blend into purple');
});

test('Filter Renderer caches translation-invariant and oversized subtrees, skips identity kernels and culls offscreen groups', () => {
  const { Renderer } = require('../filters.js');
  let filterCalls = 0;
  const ctxHints = [];
  const createCanvas = (w = 1, h = 1) => {
    const c = { width: w, height: h };
    c.getContext = (_kind, opts) => {
      ctxHints.push(opts || null);
      return {
        canvas: c,
        globalAlpha: 1,
        globalCompositeOperation: 'source-over',
        fillStyle: '#000',
        setTransform() {},
        clearRect() {},
        save() {},
        restore() {},
        fillRect() {},
        getImageData(_x, _y, iw, ih) { return { width: iw, height: ih, data: new Uint8ClampedArray(iw * ih * 4) }; },
        createImageData(iw, ih) { return { width: iw, height: ih, data: new Uint8ClampedArray(iw * ih * 4) }; },
        putImageData() {},
        drawImage() {},
      };
    };
    return c;
  };
  const renderer = new Renderer({
    createCanvas,
    player: {
      filter_padding() { return JSON.stringify({ left: 8, top: 8, right: 8, bottom: 8 }); },
      filter_rgba(w, h) { filterCalls++; return new Uint8Array(w * h * 4); },
    },
  });
  const dest = createCanvas(200, 200).getContext('2d');
  const hugeTag = 'v'.repeat(40000);
  const composites = [];
  const kind = {type: 'path', commands: segment(0), stroke: [0, 0, 0, 255]};
  freezeSnapshotPath(kind.commands);
  const runAt = (tx, ty, filters, viewport = null) => renderer.draw(dest, {
    filter_groups: [{ id: 'cloud', parent_id: null, filters, composite_operation: 'source-over', cache_as_bitmap: true, clip_ids: [] }],
    draws: [{ filter_id: 'cloud', transform: [1, 0, 0, 1, tx, ty], kind, tag: hugeTag, clip_ids: [] }],
    clips: [],
  }, {
    bounds: item => ({ left: item.transform[4], top: item.transform[5], right: item.transform[4] + 40, bottom: item.transform[5] + 30 }),
    paint() {},
    composite(_target, _surface, b) { composites.push({ ...b }); },
    viewport,
  });

  // 1. First blurred draw rasterizes once with `{ willReadFrequently: true }` and caches a compact hashed key.
  runAt(10.5, 20.25, [{ type: 'blur', blur_x: 8, blur_y: 8, quality: 1 }]);
  assert.equal(filterCalls, 1);
  assert.ok(ctxHints.some(h => h && h.willReadFrequently === true), 'filter surface requests willReadFrequently');
  assert.equal(renderer.stats().cached, 1, 'oversized >32KB key hashes instead of disabling surface cache');
  assert.ok(renderer.stats().keyBytes < 512, 'hashed cache key stays compact');

  // 2. Translating across fractional coordinates reuses cached surface with zero WASM filter_rgba calls.
  runAt(55.75, -12.5, [{ type: 'blur', blur_x: 8, blur_y: 8, quality: 1 }]);
  assert.equal(filterCalls, 1, 'translation-invariant group hits cached surface during pan');
  assert.deepEqual(composites.at(-1), { left: 47.75, top: -20.5, right: 103.75, bottom: 25.5 });

  // 3. Offscreen top-level source-over group outside viewport skips rasterization & compositing.
  const beforeComposites = composites.length;
  runAt(500, 500, [{ type: 'blur', blur_x: 12, blur_y: 12, quality: 1 }], { left: 0, top: 0, right: 200, bottom: 200 });
  assert.equal(filterCalls, 1, 'offscreen group skipped before rasterization');
  assert.equal(composites.length, beforeComposites);

  // 4. Identity filter stack (`filters: []` or `BlurFilter(0, 0)`) skips WASM filter_rgba.
  runAt(0, 0, [{ type: 'blur', blur_x: 0, blur_y: 0, quality: 1 }]);
  assert.equal(filterCalls, 1, 'zero-radius blur skips WASM filter_rgba');

  const blur = [{ type: 'blur', blur_x: 8, blur_y: 8, quality: 1 }];
  runAt(0, 0, blur);
  kind.stroke[0] = 100;
  runAt(0, 0, blur);
  assert.equal(filterCalls, 3, 'a new material invalidates unchanged geometry');
  kind.commands = segment(10);
  freezeSnapshotPath(kind.commands);
  runAt(0, 0, blur);
  assert.equal(filterCalls, 4, 'new geometry invalidates the cached raster');

  // Small, independently cached captions should fit under the pixel budget.
  const groups = Array.from({length:42},(_,i)=>({id:String(i),parent_id:null,filters:blur,
    composite_operation:'source-over',cache_as_bitmap:true,clip_ids:[]}));
  const labels = {filter_groups:groups,clips:[],draws:groups.map(g=>({
    filter_id:g.id,transform:[1,0,0,1,0,0],kind,clip_ids:[],
  }))};
  const paintLabels = () => renderer.draw(dest,labels,{
    bounds:()=>({left:0,top:0,right:16,bottom:12}),paint(){},composite(){},
  });
  paintLabels();
  const afterLabels=filterCalls;
  paintLabels();
  assert.equal(filterCalls,afterLabels);
  assert.ok(renderer.stats().pixels <= 8 * 1024 * 1024);

  // Only a mask inside the source can trim transparent blur margins. A
  // deferred owner mask must still receive the blur of pixels outside it.
  const {ClipRenderer,clipTable}=require('../path.js');
  const clipper=new ClipRenderer();
  const commands=[{op:'move_to',x:0,y:0},{op:'line_to',x:20,y:0},
    {op:'line_to',x:20,y:6},{op:'line_to',x:0,y:6},{op:'close'}];
  const mask={id:'window',components:[{commands,matrix:[1,0,0,1,0,30]}]};
  const renderWindow=(clip,group={})=>{
    const table=clipTable([clip]);
    let surface;
    renderer.draw(dest,{
      clips:[clip],filter_groups:[{id:'strip',parent_id:null,filters:blur,clip_ids:[],...group}],
      draws:[{kind,filter_id:'strip',clip_ids:[clip.id],transform:[1,0,0,1,0,0]}],
    },{
      bounds:()=>({left:0,top:0,right:20,bottom:400}),
      clipBounds:(area,ids)=>clipper.sourceBounds(area,ids,table),
      paint(){},composite(_dest,_canvas,bounds){surface=bounds;},
    });
    return surface;
  };
  assert.deepEqual(renderWindow(mask),{left:-8,top:21,right:28,bottom:45});
  const full={left:-8,top:-8,right:28,bottom:408};
  assert.deepEqual(renderWindow({...mask,invert:true}),full);
  assert.deepEqual(renderWindow(mask,{clip_ids:[mask.id]}),full);
  assert.deepEqual(renderWindow(mask,{opaque_background:[0,0,0,255]}),full);
  assert.deepEqual(renderWindow(mask,{filters:[{type:'color_matrix'}]}),full);
});

test('path bounds follow transform and geometry changes without sharing caller mutations', () => {
  const {itemBounds} = require('../accessibility.js');
  const commands = segment(3);
  const item = {alpha:1,transform:[1,0,0,1,0,0],kind:{type:'path',commands,stroke_width:2,stroke:[0,0,0,255]}};
  assert.equal(itemBounds(item).right,24);
  commands[1].x = 30;
  assert.equal(itemBounds(item).right,31);
  freezeSnapshotPath(commands);
  itemBounds(item).right = 77;
  assert.equal(itemBounds(item).right,31);
  item.transform[4] = 100;
  assert.equal(itemBounds(item).right,131);
});
