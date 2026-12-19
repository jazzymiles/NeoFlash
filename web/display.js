/* MovieClip/DisplayObject facade over the shared Rust placement graph. */
(function (global) {
  'use strict';
  const UNHANDLED = Symbol('unhandled display member');
  const paths = typeof module !== 'undefined' && module.exports ? require('./path.js') : global.NeoFlashPaths;
  function freezeSnapshotValue(value) {
    if (!value || typeof value !== 'object' || Object.isFrozen(value)) return value;
    for (const key of Object.keys(value)) {
      const child = value[key];
      if (key === 'commands' && Array.isArray(child) && !Object.isFrozen(child) && paths?.freezeSnapshotPath) {
        paths.freezeSnapshotPath(child);
      } else {
        freezeSnapshotValue(child);
      }
    }
    return Object.freeze(value);
  }
  function restoreSnapshotRows(rows, previous, matrix, sharedPaths = []) {
    for (const [index, source] of sharedPaths) {
      const commands = previous?.[source]?.kind?.commands;
      const kind = rows[index]?.kind;
      if (!Array.isArray(commands) || !Array.isArray(kind?.commands) || kind.commands.length) {
        throw new Error('Invalid snapshot geometry reference.');
      }
      kind.commands = commands;
    }
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i];
      if (row === null || Array.isArray(row) || Number.isInteger(row)) {
        const paired = Array.isArray(row) && row.length === 2;
        const source = paired ? row[0] : Number.isInteger(row) ? row : i;
        const transform = paired ? row[1] : Array.isArray(row) ? row : null;
        const old = previous?.[source];
        if (!old || (transform && (!Array.isArray(transform) || transform.length !== 6))) {
          throw new Error('Invalid snapshot delta.');
        }
        rows[i] = transform ? Object.freeze({...old, [matrix]: Object.freeze(transform)}) : old;
      } else {
        freezeSnapshotValue(row);
      }
    }
    // Extension masks and the display proxy update their local views. They
    // must never modify the baseline acknowledged by the next WASM call.
    return rows.map(row => ({...row}));
  }
  const directNativeMethods=(()=>{const key=Symbol.for('neoflash.actionscript.direct-native-methods.v1'),existing=globalThis[key];if(existing instanceof WeakSet)return existing;const registry=new WeakSet();Object.defineProperty(globalThis,key,{value:registry,configurable:true});return registry;})();
  const graphicsInstances=new WeakSet();
  class Graphics {constructor(){throw new TypeError('Graphics is created by Sprite, Shape or MovieClip; use the object.graphics property.');}}
  Graphics.__nfIs=value=>graphicsInstances.has(value);
  Graphics.__nfInitialize=()=>{throw new TypeError('Graphics cannot be used as a native base class.');};
  Object.defineProperty(Graphics,Symbol.hasInstance,{value:Graphics.__nfIs});
  // Constants are shared by every publication, but cannot be constructed or
  // extended. Unsupported modes remain named so selecting one gives a useful
  // operation diagnostic instead of an undefined value.
  function graphicsConstants(name,values) {
    const type=class {constructor(){throw new TypeError(`${name} supplies Graphics constants and cannot be constructed.`);}};
    Object.defineProperty(type,'name',{value:name});
    type.__nfInitialize=()=>{throw new TypeError(`${name} cannot be a native base class.`);};
    return Object.freeze(Object.assign(type,values));
  }
  const GradientType=graphicsConstants('GradientType',{LINEAR:'linear',RADIAL:'radial'});
  const SpreadMethod=graphicsConstants('SpreadMethod',{PAD:'pad',REFLECT:'reflect',REPEAT:'repeat'});
  const InterpolationMethod=graphicsConstants('InterpolationMethod',{RGB:'rgb',LINEAR_RGB:'linearRGB'});
  const GraphicsPathCommand=graphicsConstants('GraphicsPathCommand',{NO_OP:0,MOVE_TO:1,LINE_TO:2,CURVE_TO:3,WIDE_MOVE_TO:4,WIDE_LINE_TO:5,CUBIC_CURVE_TO:6});
  const GraphicsPathWinding=graphicsConstants('GraphicsPathWinding',{EVEN_ODD:'evenOdd',NON_ZERO:'nonZero'});
  const BlendMode=graphicsConstants('BlendMode',{ADD:'add',ALPHA:'alpha',DARKEN:'darken',DIFFERENCE:'difference',ERASE:'erase',HARDLIGHT:'hardlight',INVERT:'invert',LAYER:'layer',LIGHTEN:'lighten',MULTIPLY:'multiply',NORMAL:'normal',OVERLAY:'overlay',SCREEN:'screen',SHADER:'shader',SUBTRACT:'subtract'});
  const CapsStyle=graphicsConstants('CapsStyle',{NONE:'none',ROUND:'round',SQUARE:'square'});
  const JointStyle=graphicsConstants('JointStyle',{BEVEL:'bevel',MITER:'miter',ROUND:'round'});
  const LineScaleMode=graphicsConstants('LineScaleMode',{HORIZONTAL:'horizontal',NONE:'none',NORMAL:'normal',VERTICAL:'vertical'});
  const TriangleCulling=graphicsConstants('TriangleCulling',{NONE:'none',POSITIVE:'positive',NEGATIVE:'negative'});
  const graphicsEnums={GradientType,SpreadMethod,InterpolationMethod,GraphicsPathCommand,GraphicsPathWinding,BlendMode,CapsStyle,JointStyle,LineScaleMode,TriangleCulling};
  const vectorBrand=Symbol.for('neoflash.as3.vector.instance.v1');
  function graphicsNumbers(value,name,limit,allowVector=false) {
    const tag=value!=null&&(typeof value==='object'||typeof value==='function')?Object.getOwnPropertyDescriptor(value,vectorBrand):null;
    const vector=allowVector&&tag&&Object.hasOwn(tag,'value')&&tag.value?.version===1;
    if(!Array.isArray(value)&&!vector)throw new TypeError(`Graphics ${name} requires a dense Array${allowVector?' or typed Vector':''}.`);
    const length=value.length;
    if(!Number.isInteger(length)||length<0||length>limit)throw new RangeError(`Graphics ${name} exceeds ${limit} entries.`);
    const result=[];
    for(let i=0;i<length;i++) {
      const item=Object.getOwnPropertyDescriptor(value,String(i));
      if(!item||!Object.hasOwn(item,'value')||typeof item.value!=='number'||!Number.isFinite(item.value))throw new TypeError(`Graphics ${name}[${i}] requires a finite numeric data value; holes and accessors are unsupported.`);
      result.push(item.value);
    }
    return result;
  }
  const identity = [1, 0, 0, 1, 0, 0];
  const samePath = (a, b) => a.length === b.length && a.every((id, i) => id === b[i]);
  const within = (path, parent) => path.length >= parent.length && parent.every((id, i) => path[i] === id);
  const point = (m, x, y) => ({ x: m[0] * x + m[2] * y + m[4], y: m[1] * x + m[3] * y + m[5] });
  const multiply = (a, b) => [a[0]*b[0]+a[2]*b[1], a[1]*b[0]+a[3]*b[1], a[0]*b[2]+a[2]*b[3], a[1]*b[2]+a[3]*b[3], a[0]*b[4]+a[2]*b[5]+a[4], a[1]*b[4]+a[3]*b[5]+a[5]];
  function matrix(t) { const r=t.rotation*Math.PI/180,y=r+(t.skew||0)*Math.PI/180; return [Math.cos(r)*t.scale_x,Math.sin(r)*t.scale_x,-Math.sin(y)*t.scale_y,Math.cos(y)*t.scale_y,t.x,t.y]; }
  function inverse(m) {
    const d=m[0]*m[3]-m[1]*m[2];
    if (!Number.isFinite(d) || Math.abs(d)<1e-12) throw new RangeError('Coordinate conversion requires an invertible target transform.');
    return [m[3]/d,-m[1]/d,-m[2]/d,m[0]/d,(m[2]*m[5]-m[3]*m[4])/d,(m[1]*m[4]-m[0]*m[5])/d];
  }
  function normalizedRotation(value) { const r=value%360;return r>180?r-360:r< -180?r+360:r; }
  function nonAxisAligned(node){const m=node.local_matrix||matrix(node.transform);return Math.abs(m[1])>1e-10||Math.abs(m[2])>1e-10;}
  const textProperties=new Set(['text','textColor','length','numLines','textWidth','textHeight']);
  const unsupportedText=new Set(['htmlText','styleSheet']);
  const textValue=value=>value.replace(/\r\n?|\n/g,'\r');

  function create({player,geometry,getLevel=null,levelId=null,getGeom3D=()=>null,proxyFor,proxyForRef,referenceOf,getStage=()=>null,getStageHost=()=>null,measureText,pathBounds,onMutation=()=>{},onDiscardProvisional=null,onRedrawRegionsChange=null,getLegacyCaller=null,isLegacyCase=null,onObserveUnload=()=>{},onSuperConstruct=null,isRetiring=()=>false,isRetiringReference=()=>false,onTabChange=()=>{},onTextLink=null,isFilteredEditingTarget=()=>false,hasPointerObserver=()=>false,project,prepareLinked=()=>{},getBitmap=()=>null,getText=()=>null,getLoader=()=>null,getVideo=()=>null,getFilters=()=>null,getNet=()=>null,getNetSys=()=>null,getAudio=()=>null,getAS2Text=()=>null,getFte3D=()=>null,shapeContains=null,clipsContain=null,as2=null,beforeFilters=()=>{},beforeRaster=()=>{}}) {
    if(!geometry)throw new Error('The Rust geometry family is missing. Re-export this project.');
    const {Point,Rectangle,Matrix,ColorTransform}=geometry;
    const legacy = new Map();
    const pendingClipLoads = [];
    const clipEventForCallback = {onEnterFrame:'enterFrame',onUnload:'unload',onMouseDown:'mouseDown',onMouseMove:'mouseMove',onMouseUp:'mouseUp'};
    const buttonEventForCallback = {onPress:'press',onRelease:'release',onReleaseOutside:'releaseOutside',onRollOver:'rollOver',onRollOut:'rollOut',onDragOver:'dragOver',onDragOut:'dragOut'};
    function matchFlashKeyPress(keySpec, event = {}) {
      if (typeof keySpec !== 'string' || !keySpec) return false;
      const key = typeof event.key === 'string' ? event.key : null;
      const code = typeof event.code === 'string' ? event.code : '';
      const kc = typeof event.keyCode === 'number' ? event.keyCode : -1;
      switch (keySpec) {
        case '<Left>': return key === 'ArrowLeft' || key === 'Left' || code === 'ArrowLeft' || kc === 37;
        case '<Right>': return key === 'ArrowRight' || key === 'Right' || code === 'ArrowRight' || kc === 39;
        case '<Up>': return key === 'ArrowUp' || key === 'Up' || code === 'ArrowUp' || kc === 38;
        case '<Down>': return key === 'ArrowDown' || key === 'Down' || code === 'ArrowDown' || kc === 40;
        case '<Enter>': return key === 'Enter' || code === 'Enter' || code === 'NumpadEnter' || kc === 13;
        case '<Space>': return key === ' ' || key === 'Spacebar' || code === 'Space' || kc === 32;
        case '<Tab>': return key === 'Tab' || code === 'Tab' || kc === 9;
        case '<Escape>': return key === 'Escape' || key === 'Esc' || code === 'Escape' || kc === 27;
        case '<Backspace>': return key === 'Backspace' || code === 'Backspace' || kc === 8;
        case '<Delete>': return key === 'Delete' || key === 'Del' || code === 'Delete' || kc === 46;
        case '<Home>': return key === 'Home' || code === 'Home' || kc === 36;
        case '<End>': return key === 'End' || code === 'End' || kc === 35;
        case '<PageUp>': return key === 'PageUp' || code === 'PageUp' || kc === 33;
        case '<PageDown>': return key === 'PageDown' || code === 'PageDown' || kc === 34;
        case '<Insert>': return key === 'Insert' || code === 'Insert' || kc === 45;
        default: break;
      }
      if (key !== null && [...key].length === 1) return key === keySpec;
      if (key === null && kc > 0 && [...keySpec].length === 1) {
        if (keySpec >= 'a' && keySpec <= 'z') return !event.shiftKey && kc === keySpec.toUpperCase().charCodeAt(0);
        if (keySpec >= 'A' && keySpec <= 'Z') return Boolean(event.shiftKey) && kc === keySpec.charCodeAt(0);
        return kc === keySpec.charCodeAt(0);
      }
      return false;
    }
    const staticTextLifetimes = new Map();
    let accProps = new WeakMap(), spriteSoundTransforms = new WeakMap(), securitySandboxes = new WeakMap();
    function checkDomainAllowed(domainOrUrl) {
      const ns = getNetSys();
      if (ns?.isDomainAllowed) return ns.isDomainAllowed(domainOrUrl);
      const raw = String(domainOrUrl ?? '').trim().toLowerCase();
      if (!raw || raw === '*') return true;
      const pageHost = String(global.location?.hostname || 'localhost').toLowerCase();
      return raw === pageHost;
    }
    function setSecuritySandbox(target, spec) {
      descriptor(target);
      if (spec === null || spec === undefined) {
        securitySandboxes.delete(target);
        getNetSys()?.setObjectSecurityDomain?.(target, null);
        return;
      }
      if (typeof spec === 'string') {
        securitySandboxes.set(target, { domain: spec });
        getNetSys()?.setObjectSecurityDomain?.(target, spec);
      } else if (typeof spec === 'object') {
        securitySandboxes.set(target, { ...spec });
        getNetSys()?.setObjectSecurityDomain?.(target, spec);
      }
    }
    function isNodeInaccessible(node, list) {
      const ns = getNetSys();
      const pubOrigin = getNet()?.publicationOrigin?.() || '';
      for (let cur = node; cur; cur = parentNode(cur, list)) {
        const proxy = nodeProxy(cur);
        const sb = securitySandboxes.get(proxy);
        if (sb) {
          if (sb.childAllowsParent === true) continue;
          if (sb.inaccessible === true || sb.childAllowsParent === false) return true;
          if (sb.domain && !checkDomainAllowed(sb.domain)) return true;
        }
        if (ns?.isObjectInaccessible?.(proxy)) return true;
        if (cur.owner === 'loader') {
          let loadedUrl = '';
          try { loadedUrl = getLoader()?.urlForDisplay?.(proxy) || proxy?.contentLoaderInfo?.url || ''; } catch (_) {}
          if (typeof loadedUrl === 'string' && /^https?:\/\//i.test(loadedUrl) && pubOrigin) {
            try {
              const parsed = new URL(loadedUrl);
              if (parsed.origin !== pubOrigin && !checkDomainAllowed(parsed.hostname)) return true;
            } catch (_) {}
          }
        }
      }
      return false;
    }
    let touchDragId = null;
    let graphicsVectors = {
      intVector: values => Array.from(values, v => v | 0),
      numberVector: values => Array.from(values, Number),
      dataVector: values => Array.from(values),
    };
    function setGraphicsVectorFactories(factories = {}) {
      if (typeof factories.intVector === 'function') graphicsVectors.intVector = factories.intVector;
      if (typeof factories.numberVector === 'function') graphicsVectors.numberVector = factories.numberVector;
      if (typeof factories.dataVector === 'function') graphicsVectors.dataVector = factories.dataVector;
    }
    const graph=typeof player.runtime_snapshot_json==='function';
    const refKeyMemo=new WeakMap();
    const refKey=ref=>{
      if(ref===null||typeof ref!=='object')return JSON.stringify(ref);
      let cached=refKeyMemo.get(ref);
      if(cached!==undefined)return cached;
      if(!Array.isArray(ref)&&typeof ref.id==='string'&&typeof ref.generation==='string'){
        let count=0,std=true;
        for(const k in ref){if((count===0&&k!=='id')||(count===1&&k!=='generation')||count>=2){std=false;break;}count++;}
        if(std&&count===2&&!/["\\\x00-\x1f]/.test(ref.id)&&!/["\\\x00-\x1f]/.test(ref.generation)){
          cached=`{"id":"${ref.id}","generation":"${ref.generation}"}`;
          refKeyMemo.set(ref,cached);
          return cached;
        }
      }
      cached=JSON.stringify(ref);
      refKeyMemo.set(ref,cached);
      return cached;
    };
    const nodeKey=node=>graph?refKey(node.object_ref):JSON.stringify(node.path);
    const nodeProxy=node=>graph?proxyForRef(node.object_ref):proxyFor(node.path);
    const invoke=(target,name,...args)=>player[(graph?'object_':'')+name](referenceOf(target).key,...args);
    function isStaticTextNode(node) {
      if (!node || node.owner !== 'text' || node.kind?.type !== 'text') return false;
      const id = node.lifetime_id || nodeKey(node);
      if (!staticTextLifetimes.has(id)) staticTextLifetimes.set(id, !node.name);
      return staticTextLifetimes.get(id);
    }
    let snapshotCache=null,nodesCache=null,childMapCache=null,as2SettingsCache=null;
    const extMasks=new Map(),explicitBitmapCache=new Map(),pendingGraphicsOps=new Map(),graphicsDrawStates=new Map();
    const ownerCache=new Map(),descriptorCache=new Map();
    // Graph keys already include the generation. A legacy authored path can
    // refer to different placements, so it still needs a separate lifetime.
    const placementKey=(key,lifetime)=>graph?key:`${key}\0${lifetime}`;
    function referenceAlive(key){
      // Only a current graph snapshot proves presence. A miss may be an
      // off-stage reference, and a mutation can invalidate the whole index.
      // Never force a new snapshot merely to check a reference.
      return nodesCache?.__byKey?.has(key)||player.object_alive(key);
    }
    let flushingGraphics=false;
    const GRAPHICS_CHUNK_THRESHOLD=2048;
    function flushTargetGraphics(k){
      if(flushingGraphics)return;
      const ops=pendingGraphicsOps.get(k);
      if(!ops||!ops.length){pendingGraphicsOps.delete(k);return;}
      pendingGraphicsOps.delete(k);
      if(typeof player.object_alive==='function'&&!player.object_alive(k))return;
      flushingGraphics=true;
      try{
        player.graphics_apply(k,JSON.stringify(ops));
      }finally{
        flushingGraphics=false;
      }
    }
    function flushGraphics(){
      if(flushingGraphics||pendingGraphicsOps.size===0)return;
      flushingGraphics=true;
      try{
        const entries=[...pendingGraphicsOps.entries()];
        pendingGraphicsOps.clear();
        for(const [k,ops] of entries){
          if(!ops.length)continue;
          if(typeof player.object_alive==='function'&&!player.object_alive(k))continue;
          player.graphics_apply(k,JSON.stringify(ops));
        }
      }finally{
        flushingGraphics=false;
      }
    }
    const readOnlyPlayerMethods=new Set([
      'runtime_snapshot_json','display_nodes_json','scene_json','accessibility_json',
      // Draining lifecycle packets and changing transport do not change the displayed frame.
      'enable_lifecycle','lifecycle_next_step_json','set_authored_display_events','set_playing',
      'object_ref','object_alive','lifetime_id','reset_generation','lifecycle_depth','current_frame','total_frames',
      'is_playing','script_overflowed','is_dispatch_current','timeline_sound_resources_json',
      'stream_offsets_json','timeline_video_sources_json','video_source_spec_json','video_manifest_json',
      'property','object_property','visible','object_visible',
      'clip_frame','object_frame','clip_frame_count','object_frame_count',
      'clip_metadata','object_metadata','resolve_frame','object_resolve_frame',
      'resolve_frame_as2','object_resolve_frame_as2','scene_count','object_scene_count',
      'resolve_goto','object_resolve_goto','scene_step','object_scene_step',
      'child_path','stage_children_json','object_input_info','object_text_info',
      'object_video_info','object_bitmap','object_smoothing','object_pixel_snapping',
      'object_mask','object_scroll_rect','object_filters','object_matrix',
      'object_color_transform','as2_get_depth','as2_next_depth','as2_child_at_depth',
      'as2_target_path','as2_resolve_target','as2_resolve_target_case','as2_root',
      'as2_is_frame_loaded','bitmap_info','bitmap_pixels','bitmap_locked_pixels','bitmap_pixels_transformed',
      'bitmap_get_pixels','bitmap_get_pixel','bitmap_get_pixel_u32','bitmap_histogram_json','bitmap_encode_png',
      'bitmap_encode_jpeg','bitmap_generate_filter_rect','bitmap_draw_snapshot','bitmap_render_snapshot','bitmap_render_runtime_snapshot',
      'filter_padding','filter_rgba','amf_encode','amf_decode','sol_encode','sol_decode',
      'text_layout_json','text_query_json','portable_measure_text_json',
      'parse_html_text_json','serialize_html_text_json','text_to_outlines_json',
      'loader_content','scripts_json','sound_commands_json','video_commands_json','display_events_json',
      'object_button_sound_transform_json','has_pending_published_retirements','as2_sound_resource',
    ]);
    const graphicsFlushReadMethods=new Set([
      'scene_json','display_nodes_json','accessibility_json','runtime_snapshot_delta_json',
      'bitmap_draw_snapshot','bitmap_render_snapshot','bitmap_render_runtime_snapshot',
    ]);
    const visualOnlyPlayerMethods=new Set([
      'set_property','object_set_property','set_visible','object_set_visible',
      'set_text','object_set_text','set_text_color','object_set_text_color',
      'object_text_update','object_text_fit_portable','as2_text_fit',
      'object_set_matrix','object_set_color_transform','object_set_filters',
      'object_set_scroll_rect','object_set_mask','object_set_bitmap',
      'object_set_smoothing','object_set_pixel_snapping','object_video_update',
      'graphics_apply','graphics_copy_from','set_morph_shape_ops','set_text_line_draws',
      'stop_all_sounds','object_set_button_sound_transform',
      'bitmap_create','bitmap_set_pixels','bitmap_color_transform','bitmap_apply_filter',
      'bitmap_draw_rgba','bitmap_draw_rgba_blended','bitmap_draw_rgba_shader','bitmap_set_pixel','bitmap_set_pixel_u32','bitmap_fill_rect','bitmap_fill_rect_u32',
      'bitmap_copy_pixels','bitmap_copy_pixels_u32','bitmap_clone','bitmap_scroll','bitmap_scroll_u32','bitmap_lock_u32','bitmap_unlock_u32','bitmap_dispose','pixel_decode','pixel_release',
    ]);
    if(!player.__nfInvalidators)player.__nfInvalidators=[];
    if(!player.__nfWrapped){
      player.__nfWrapped=true;
      player.__nfGraphicsFlushers=[];
      player.__nfRawSnapshot=null;
      const methodNames=new Set();
      for(let cur=player;cur&&cur!==Object.prototype;cur=Object.getPrototypeOf(cur)){
        for(const k of Object.getOwnPropertyNames(cur)){
          if(k==='constructor'||k==='free'||k.startsWith('__'))continue;
          const desc=Object.getOwnPropertyDescriptor(cur,k);
          if(desc&&typeof desc.value==='function')methodNames.add(k);
        }
      }
      for(const methodName of methodNames){
        if(methodName==='runtime_snapshot_json'){
          const orig=player.runtime_snapshot_json;
          Object.defineProperty(player,'runtime_snapshot_json',{
            configurable:true,writable:true,
            value:function(...args){
              for(const fl of (player.__nfGraphicsFlushers||[]))fl();
              if(player.__nfRawSnapshot!==null)return player.__nfRawSnapshot;
              const raw=orig.apply(this,args);
              player.__nfRawSnapshot=raw;
              return raw;
            },
          });
          continue;
        }
        if(graphicsFlushReadMethods.has(methodName)){
          const orig=player[methodName];
          Object.defineProperty(player,methodName,{
            configurable:true,writable:true,
            value:function(...args){
              for(const fl of (player.__nfGraphicsFlushers||[]))fl();
              return orig.apply(this,args);
            },
          });
          continue;
        }
        if(methodName==='object_movieclip_pointer'){
          const orig=player.object_movieclip_pointer;
          Object.defineProperty(player,'object_movieclip_pointer',{
            configurable:true,writable:true,
            value:function(...args){
              const changed=orig.apply(this,args);
              if(changed){
                player.__nfRawSnapshot=null;
                for(const inv of player.__nfInvalidators)inv(false,false);
              }
              return changed;
            },
          });
          continue;
        }
        if(readOnlyPlayerMethods.has(methodName))continue;
        const orig=player[methodName];
        const visualOnly=visualOnlyPlayerMethods.has(methodName);
        Object.defineProperty(player,methodName,{
          configurable:true,writable:true,
          value:function(...args){
            if(methodName==='as2_duplicate'||methodName==='graphics_copy_from'||methodName==='as2_render_command'){
              for(const fl of (player.__nfGraphicsFlushers||[]))fl();
            }
            // Play/stop change clock and sound transport, neither of which
            // appears in a display snapshot. Navigation can replace children
            // and must still invalidate the cache even on the current frame.
            let isReadOnlyCmd=(methodName==='control'||methodName==='object_control')&&
              (args[1]==='play'||args[1]==='stop');
            if((methodName==='as2_settings_command'||methodName==='as2_render_command'||methodName==='as2_input_command')&&typeof args[args.length-1]==='string'&&args[args.length-1].includes('"op":"get"')){
              isReadOnlyCmd=true;
            }
            const prevFrame=methodName==='step'&&typeof this.current_frame==='function'?this.current_frame():-1;
            const result=orig.apply(this,args);
            const nextFrame=methodName==='step'&&typeof this.current_frame==='function'?this.current_frame():-2;
            const noopStep=methodName==='step'&&prevFrame>=0&&prevFrame===nextFrame;
            if(!isReadOnlyCmd){
              if(!noopStep)player.__nfRawSnapshot=null;
              for(const inv of player.__nfInvalidators)inv(visualOnly,methodName==='reset',methodName,args,result,noopStep);
            }
            return result;
          },
        });
      }
    }
    function updateNodeTransformInCache(key,name,value){
      if(!graph||!nodesCache?.__byKey)return false;
      const node=nodesCache.__byKey.get(key);
      if(!node||!node.transform)return false;
      if (Object.isFrozen(node.transform)) node.transform = {...node.transform};
      if(name==='x'||name==='y'){
        node.transform[name]=value;
        if (node.local_matrix && Object.isFrozen(node.local_matrix)) node.local_matrix = node.local_matrix.slice();
        if(node.local_matrix)node.local_matrix[name==='x'?4:5]=value;
        if(node.content_local_matrix)node.content_local_matrix=node.scroll_rect?multiply(node.local_matrix||matrix(node.transform),[1,0,0,1,-node.scroll_rect.x,-node.scroll_rect.y]):(node.local_matrix||matrix(node.transform));
      }else if((name==='rotation'||(name==='scale_x'&&value>=0)||(name==='scale_y'&&value>=0))&&!node.transform.skew){
        node.transform[name]=name==='rotation'?(value%360):value;
        if(node.local_matrix)node.local_matrix=matrix(node.transform);
        if(node.content_local_matrix)node.content_local_matrix=node.scroll_rect?multiply(node.local_matrix||matrix(node.transform),[1,0,0,1,-node.scroll_rect.x,-node.scroll_rect.y]):(node.local_matrix||matrix(node.transform));
      }else{
        return false;
      }
      const updateWorld=n=>{
        const localM=n.content_local_matrix||n.local_matrix||matrix(n.transform);
        const p=n.parent_ref?nodesCache.__byKey.get(refKey(n.parent_ref)):null;
        n.world=p?multiply(p.world,localM):localM;
        if(n.children?.length){
          for(const chRef of n.children){
            const ch=nodesCache.__byKey.get(refKey(chRef));
            if(ch)updateWorld(ch);
          }
        }
      };
      updateWorld(node);
      return true;
    }
    player.__nfInvalidators.push((visualOnly,isReset,methodName,args,result,noopStep)=>{
      if(noopStep&&nodesCache&&!nodesCache.__hasMultiFrameChild)return;
      if(noopStep)player.__nfRawSnapshot=null;
      snapshotCache=null;
      if(methodName==='object_input_update'&&nodesCache?.__byKey?.has(args[0])
          &&typeof player.object_input_info==='function'){
        // Pointer flags don't move a placement. Read back the normalized Rust
        // state (including tabEnabled) before any callbacks inspect this clip.
        // Leave the full snapshot dirty for the next paint and semantics pass.
        try{nodesCache.__byKey.get(args[0]).input=JSON.parse(player.object_input_info(args[0]));}
        catch(_){nodesCache=null;}
      }else if(methodName==='object_set_visible' && result===true && typeof args?.[1]==='boolean'
          && nodesCache?.__byKey?.get(args[0])?.visible===args[1]) {
        // Preserve the override in the player even when it matches the local
        // placement value. Descendants still have the same inherited visibility.
      }else if(methodName==='object_set_property'&&result===true&&args?.length===3&&updateNodeTransformInCache(args[0],args[1],args[2])){
        // Updated transform and world matrices in-place in nodesCache.
      }else{
        nodesCache=null;
      }
      if(!visualOnly)childMapCache=null;
      if(isReset){snapshotBase=null;pendingGraphicsOps.clear();graphicsDrawStates.clear();ownerCache.clear();descriptorCache.clear();as2SettingsCache=null;extMasks.clear();explicitBitmapCache.clear();}
    });
    if(Array.isArray(player.__nfGraphicsFlushers))player.__nfGraphicsFlushers.push(flushGraphics);
    function invalidateDisplayCaches(){
      snapshotCache=null;
      nodesCache=null;
      for(const inv of (player.__nfInvalidators||[])){
        try{inv(true,false,'js_display_state',[],true,false);}catch(_){}
      }
    }
    function rectCommands(x,y,w,h){
      return [{op:'move_to',x,y},{op:'line_to',x:x+w,y},{op:'line_to',x:x+w,y:y+h},{op:'line_to',x,y:y+h},{op:'close'}];
    }
    function ellipseCommands(w,h){
      const rx=w/2,ry=h/2,cx=rx,cy=ry,k=0.5522847498307936,kx=rx*k,ky=ry*k;
      return [
        {op:'move_to',x:cx+rx,y:cy},
        {op:'cubic_to',cx1:cx+rx,cy1:cy+ky,cx2:cx+kx,cy2:cy+ry,x:cx,y:cy+ry},
        {op:'cubic_to',cx1:cx-kx,cy1:cy+ry,cx2:cx-rx,cy2:cy+ky,x:cx-rx,y:cy},
        {op:'cubic_to',cx1:cx-rx,cy1:cy-ky,cx2:cx-kx,cy2:cy-ry,x:cx,y:cy-ry},
        {op:'cubic_to',cx1:cx+kx,cy1:cy-ry,cx2:cx+rx,cy2:cy-ky,x:cx+rx,y:cy},
        {op:'close'},
      ];
    }
    function buildMaskComponentsForNode(n,inheritedClips){
      const geom=[],alpha=[];
      let hasSoftAlpha=false;
      const ct=n.concatenated_color_transform||null;
      const ctAlphaMul=Number.isFinite(ct?.multipliers?.[3])?ct.multipliers[3]:(Number.isFinite(n.transform?.alpha)?n.transform.alpha:1);
      const ctAlphaOff=Number.isFinite(ct?.offsets?.[3])?ct.offsets[3]/255:0;
      const nodeAlpha=Math.max(0,Math.min(1,ctAlphaMul+ctAlphaOff));
      if(nodeAlpha<1||ctAlphaOff!==0)hasSoftAlpha=true;
      const shapeSolidAlpha=kind=>{
        if(kind.fill_gradient||kind.fill_bitmap||!kind.fill)return nodeAlpha;
        const fa=Math.max(0,Math.min(1,(kind.fill[3]??255)/255));
        if(fa<1)hasSoftAlpha=true;
        return Math.max(0,Math.min(1,fa*ctAlphaMul+ctAlphaOff));
      };
      const composeMaskGradient=grad=>{
        if(!grad||!ct||(ctAlphaMul===1&&ctAlphaOff===0))return grad;
        return {
          ...grad,
          stops:(grad.stops||[]).map(s=>({
            ...s,
            color:[
              s.color[0],s.color[1],s.color[2],
              Math.max(0,Math.min(255,Math.round(s.color[3]*ctAlphaMul+(ct.offsets?.[3]||0)))),
            ],
          })),
        };
      };
      const composeMaskBitmapCt=baseCt=>{
        const b=baseCt||identityColor;
        if(!ct)return b;
        return {
          multipliers:[b.multipliers[0]*ct.multipliers[0],b.multipliers[1]*ct.multipliers[1],b.multipliers[2]*ct.multipliers[2],b.multipliers[3]*ct.multipliers[3]],
          offsets:[b.offsets[0]*ct.multipliers[0]+ct.offsets[0],b.offsets[1]*ct.multipliers[1]+ct.offsets[1],b.offsets[2]*ct.multipliers[2]+ct.offsets[2],b.offsets[3]*ct.multipliers[3]+ct.offsets[3]],
        };
      };
      const baseClips=[...new Set([...(n.clip_ids||[]),...inheritedClips])];
      for(const kind of [...nodeShapes(n),...(n.graphics||[])]){
        if(kind.type==='rectangle'){
          const hasFill=Boolean((kind.fill&&kind.fill[3]>0)||kind.fill_gradient||kind.fill_bitmap);
          if(!hasFill||!(kind.width>0&&kind.height>0))continue;
          const cmds=rectCommands(0,0,kind.width,kind.height);
          geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
          const ac={commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:shapeSolidAlpha(kind),clip_ids:baseClips};
          if(kind.fill_gradient){ac.fill_gradient=composeMaskGradient(kind.fill_gradient);ac.alpha=1;hasSoftAlpha=true;}
          if(kind.fill_bitmap){ac.fill_bitmap={...kind.fill_bitmap,color_transform:composeMaskBitmapCt(kind.fill_bitmap.color_transform)};ac.alpha=1;hasSoftAlpha=true;}
          alpha.push(ac);
        }else if(kind.type==='ellipse'){
          const hasFill=Boolean((kind.fill&&kind.fill[3]>0)||kind.fill_gradient||kind.fill_bitmap);
          if(!hasFill||!(kind.width>0&&kind.height>0))continue;
          const cmds=ellipseCommands(kind.width,kind.height);
          geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
          const ac={commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:shapeSolidAlpha(kind),clip_ids:baseClips};
          if(kind.fill_gradient){ac.fill_gradient=composeMaskGradient(kind.fill_gradient);ac.alpha=1;hasSoftAlpha=true;}
          if(kind.fill_bitmap){ac.fill_bitmap={...kind.fill_bitmap,color_transform:composeMaskBitmapCt(kind.fill_bitmap.color_transform)};ac.alpha=1;hasSoftAlpha=true;}
          alpha.push(ac);
        }else if(kind.type==='path'||kind.type==='gradient_path'||kind.type==='painted_path'){
          const hasFill=Boolean((kind.fill&&kind.fill[3]>0)||kind.fill_gradient||kind.fill_bitmap);
          if(!hasFill||!kind.commands?.length)continue;
          const rule=kind.fill_rule||'nonzero';
          geom.push({commands:kind.commands,fill_rule:rule,matrix:n.world,clip_ids:baseClips});
          const ac={commands:kind.commands,fill_rule:rule,matrix:n.world,alpha:shapeSolidAlpha(kind),clip_ids:baseClips};
          if(kind.fill_gradient){ac.fill_gradient=composeMaskGradient(kind.fill_gradient);ac.alpha=1;hasSoftAlpha=true;}
          if(kind.fill_bitmap){ac.fill_bitmap={...kind.fill_bitmap,color_transform:composeMaskBitmapCt(kind.fill_bitmap.color_transform)};ac.alpha=1;hasSoftAlpha=true;}
          alpha.push(ac);
        }else if(kind.type==='bitmap_pixels'){
          if(!(kind.width>0&&kind.height>0))continue;
          const cmds=rectCommands(0,0,kind.width,kind.height);
          const fb={pixel_ref:kind.pixel_ref,width:kind.width,height:kind.height,revision:kind.revision,color_transform:composeMaskBitmapCt(kind.color_transform),matrix:[1,0,0,1,0,0],repeat:false,smoothing:Boolean(kind.smoothing)};
          geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
          alpha.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:1,clip_ids:baseClips,fill_bitmap:fb});
          hasSoftAlpha=true;
        }else if(kind.type==='video_frame'){
          if(!(kind.width>0&&kind.height>0))continue;
          const cmds=rectCommands(0,0,kind.width,kind.height);
          geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
          alpha.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:nodeAlpha,clip_ids:baseClips});
        }else if(kind.type==='text_field'){
          let added=false;
          const th=getText?.();
          if(th?.layout){
            try{
              const lay=th.layout(kind.field);
              const fh=Math.max(1,(kind.field.format?.size||12)*1.2);
              for(const line of (lay?.lines||[])){
                const lw=Number.isFinite(line.width)&&line.width>0?line.width:(line.text?line.text.length*(kind.field.format?.size||12)*0.6:0);
                const lh=Number.isFinite(line.height)&&line.height>0?line.height:fh;
                if(!(lw>0&&lh>0))continue;
                let x0=line.x||0,y0=line.y||0,x1=x0+lw,y1=y0+lh;
                if(kind.field.box){x0=Math.max(0,x0);y0=Math.max(0,y0);x1=Math.min(kind.field.box.width,x1);y1=Math.min(kind.field.box.height,y1);}
                if(x1>x0&&y1>y0){
                  const cmds=rectCommands(x0,y0,x1-x0,y1-y0);
                  geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
                  alpha.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:nodeAlpha,clip_ids:baseClips});
                  added=true;
                }
              }
            }catch(_){}
          }
          if(!added){
            const b=kind.field.box?{left:0,top:0,right:kind.field.box.width,bottom:kind.field.box.height}:th?.bounds?.({...kind.field,alpha:255},true);
            if(b&&b.right>b.left&&b.bottom>b.top){
              const cmds=rectCommands(b.left,b.top,b.right-b.left,b.bottom-b.top);
              geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
              alpha.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:nodeAlpha,clip_ids:baseClips});
            }
          }
        }else if(kind.type==='text'){
          const lines=(kind.text||'').split('\n'),lh=Math.max(1,(kind.font_size||12)*1.2);
          for(let li=0;li<lines.length;li++){
            if(!lines[li])continue;
            const lw=measureText?measureText(lines[li],kind):lines[li].length*(kind.font_size||12)*0.6;
            if(lw>0){
              const cmds=rectCommands(0,li*lh,lw,lh);
              geom.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,clip_ids:baseClips});
              alpha.push({commands:cmds,fill_rule:'nonzero',matrix:n.world,alpha:nodeAlpha,clip_ids:baseClips});
            }
          }
        }
      }
      return {geom,alpha,hasSoftAlpha};
    }
    function enrichSnapshot(snap){
      if(!snap)return snap;
      const objs=indexNodes(snap.objects||[]),byKey=objs.__byKey;
      if(extMasks.size>0){
        for(const [tKey,mKey] of [...extMasks.entries()]){
          if(!player.object_alive(tKey)||!player.object_alive(mKey))extMasks.delete(tKey);
        }
        const ordered=[],visited=new Set(),visiting=new Set();
        const visitTarget=tKey=>{
          if(visited.has(tKey)||visiting.has(tKey))return;
          const mKey=extMasks.get(tKey);if(!mKey)return;
          visiting.add(tKey);
          for(const [otherT] of extMasks.entries()){
            const otherNode=byKey.get(otherT),mNode=byKey.get(mKey);
            if(otherNode&&mNode&&descendant(mNode,otherNode,snap.objects))visitTarget(otherT);
          }
          visiting.delete(tKey);visited.add(tKey);ordered.push([tKey,mKey]);
        };
        for(const tKey of extMasks.keys())visitTarget(tKey);
        const consumedMaskNodes=new Set();
        snap.clips=snap.clips||[];
        for(const [tKey,mKey] of ordered){
          const tNode=byKey.get(tKey),mNode=byKey.get(mKey);
          if(!tNode||!mNode)continue;
          const clipId=`ext-mask-${tNode.object_ref.generation}-${tNode.object_ref.id}`;
          const geom=[],alpha=[];let hasSoft=false;
          for(const n of snap.objects){
            if(!descendant(n,mNode,snap.objects))continue;
            consumedMaskNodes.add(nodeKey(n));
            const built=buildMaskComponentsForNode(n,[]);
            geom.push(...built.geom);
            alpha.push(...built.alpha);
            if(built.hasSoftAlpha)hasSoft=true;
          }
          const clipObj={id:clipId,invert:false,components:geom};
          const targetCached=explicitBitmapCache.has(tKey)?explicitBitmapCache.get(tKey):Boolean(tNode.cache_as_bitmap||tNode.filters?.length);
          const maskCached=explicitBitmapCache.has(mKey)?explicitBitmapCache.get(mKey):Boolean(mNode.cache_as_bitmap||mNode.filters?.length);
          if(hasSoft&&targetCached&&maskCached)clipObj.alpha_components=alpha;
          if(!snap.clips.some(c=>c.id===clipId))snap.clips.push(clipObj);
          const targetSubKeys=new Set();
          for(const n of snap.objects){
            if(descendant(n,tNode,snap.objects)){
              targetSubKeys.add(nodeKey(n));
              n.clip_ids=n.clip_ids?[...n.clip_ids,clipId]:[clipId];
            }
          }
          for(const draw of (snap.draws||[])){
            if(targetSubKeys.has(refKey(draw.owner_ref))){
              draw.clip_ids=draw.clip_ids?[...draw.clip_ids,clipId]:[clipId];
            }
          }
          for(const fg of (snap.filter_groups||[])){
            if(targetSubKeys.has(refKey(fg.owner_ref))){
              fg.clip_ids=fg.clip_ids?[...fg.clip_ids,clipId]:[clipId];
            }
          }
          for(const sem of (snap.semantics||[])){
            if(targetSubKeys.has(refKey(sem.owner_ref))){
              sem.clip_ids=sem.clip_ids?[...sem.clip_ids,clipId]:[clipId];
            }
          }
        }
        if(consumedMaskNodes.size>0){
          for(const n of snap.objects){
            if(consumedMaskNodes.has(nodeKey(n)))n.effective_visible=false;
          }
          snap.draws=(snap.draws||[]).filter(d=>!consumedMaskNodes.has(refKey(d.owner_ref)));
          snap.semantics=(snap.semantics||[]).filter(s=>!consumedMaskNodes.has(refKey(s.owner_ref)));
        }
      }
      const fte=getFte3D?.();
      if(fte&&snap.filter_groups?.length){
        for(const fg of snap.filter_groups){
          const spec=fte.getActiveBlendShaderSpecForKey?.(refKey(fg.owner_ref));
          if(spec)fg.composite_operation='shader:'+JSON.stringify(spec);
        }
      }
      return snap;
    }
    function indexNodes(list){
      if(!list.__byKey){
        const byKey=new Map();
        let hasMultiFrameChild=false;
        for(const node of list){
          if((node.parent_ref!==null&&node.total_frames>1)||node.owner==='loader')hasMultiFrameChild=true;
          const k=nodeKey(node);
          byKey.set(k,node);
          const lifetime=graph?node.object_ref?.generation:node.lifetime_id;
          if(lifetime){
            const ck=placementKey(k,lifetime);
            if(!ownerCache.has(ck))ownerCache.set(ck,{owner:node.owner,staticText:isStaticTextNode(node)});
            descriptorCache.set(ck,node);
          }
        }
        Object.defineProperty(list,'__byKey',{value:byKey,enumerable:false});
        Object.defineProperty(list,'__hasMultiFrameChild',{value:hasMultiFrameChild,enumerable:false});
      }
      return list;
    }
    let snapshotBase = null;
    function readSnapshot() {
      if (typeof player.runtime_snapshot_delta_json === 'function') {
        try {
          const packet = JSON.parse(player.runtime_snapshot_delta_json(snapshotBase?.token || 0));
          const {base, token, objects, draws, semantics, clips, filter_groups} = packet;
          if (base && base !== snapshotBase?.token) throw new Error('Snapshot base is stale.');
          if (!base && !token) {
            snapshotBase = null;
            return packet;
          }
          const previous = base ? snapshotBase : null;
          const restored = {
            objects: restoreSnapshotRows(objects, previous?.objects, 'world', packet.object_paths),
            draws: restoreSnapshotRows(draws, previous?.draws, 'transform', packet.draw_paths),
            semantics, clips, filter_groups,
          };
          snapshotBase = token ? {token, objects, draws} : null;
          return restored;
        } catch (_) {
          snapshotBase = null;
        }
      }
      return JSON.parse(player.runtime_snapshot_json());
    }
    function snapshot(){
      if(!graph)return null;
      flushGraphics();
      if(!snapshotCache){
        snapshotCache=readSnapshot();
        nodesCache=indexNodes(snapshotCache.objects);
        enrichSnapshot(snapshotCache);
      }
      return snapshotCache;
    }
    function nodes() {
      flushGraphics();
      if(nodesCache)return nodesCache;
      if(graph)return snapshot().objects;
      nodesCache=indexNodes(JSON.parse(player.display_nodes_json()));
      return nodesCache;
    }
    function descriptor(target, list=nodes()) {
      const ref=referenceOf(target);
      if (!ref || !alive(target)) throw new ReferenceError('Display object was removed, replaced, or belongs to another player.');
      const ck=placementKey(ref.key,ref.lifetime);
      const result=(list.__byKey?list.__byKey.get(ref.key):list.find(node=>nodeKey(node)===ref.key))
        ||(isRetiring(target)?descriptorCache.get(ck):null);
      if (!result) throw new ReferenceError('Display object is no longer active.');
      if(!ownerCache.has(ck))ownerCache.set(ck,{owner:result.owner,staticText:isStaticTextNode(result)});
      return result;
    }
    function ownerInfo(target, list=null) {
      const ref=referenceOf(target);
      if (!ref || !alive(target)) throw new ReferenceError('Display object was removed, replaced, or belongs to another player.');
      const ck=placementKey(ref.key,ref.lifetime);
      let info=ownerCache.get(ck);
      if(!info){
        const node=descriptor(target,list||nodes());
        info={owner:node.owner,staticText:isStaticTextNode(node)};
        ownerCache.set(ck,info);
      }
      return info;
    }
    function ownerOf(target, list=null) {
      return ownerInfo(target,list).owner;
    }
    function ensureChildMap() {
      if(childMapCache)return childMapCache;
      const list=nodes();
      childMapCache=new Map();
      for(const node of list){
        const k=nodeKey(node),byName=new Map();
        const childList=graph
          ?(node.children||[]).map(ref=>list.__byKey?list.__byKey.get(refKey(ref)):list.find(n=>nodeKey(n)===refKey(ref))).filter(Boolean)
          :list.filter(n=>n.path.length===node.path.length+1&&within(n.path,node.path));
        for(const ch of childList){
          if(ch.name&&!byName.has(ch.name))byName.set(ch.name,{name:ch.name,object_ref:ch.object_ref,path:ch.path});
        }
        childMapCache.set(k,{byName});
      }
      return childMapCache;
    }
    function childByName(target, name) {
      const ref=referenceOf(target);
      if(!ref||!alive(target))return undefined;
      return ensureChildMap().get(ref.key)?.byName.get(name);
    }
    function hasChild(target, name) {
      const ref=referenceOf(target);
      if(!ref||!alive(target))return false;
      const entry=ensureChildMap().get(ref.key);
      return Boolean(entry?.byName.has(name));
    }
    function parentNode(node,list) {
      return graph?(node.parent_ref?(list.__byKey?list.__byKey.get(refKey(node.parent_ref)):list.find(n=>nodeKey(n)===refKey(node.parent_ref))):null):list.find(n=>samePath(n.path,node.path.slice(0,-1))&&node.path.length>0);
    }
    function descendant(node,parent,list) {
      if(!graph)return within(node.path,parent.path);
      for(let current=node;current;current=parentNode(current,list))if(nodeKey(current)===nodeKey(parent))return true;
      return false;
    }
    function relative(node, target, list) {
      if (!target) return node.world;
      if (nodeKey(node) === nodeKey(target)) return identity;
      if (!target.scroll_rect && target.world[0] === 1 && target.world[1] === 0 && target.world[2] === 0 && target.world[3] === 1 && target.world[4] === 0 && target.world[5] === 0) {
        return node.world;
      }
      if (descendant(node,target,list)) {
        const chain=[];
        for(let current=node;nodeKey(current)!==nodeKey(target);current=parentNode(current,list))chain.push(current);
        let result=identity;for(const child of chain.reverse())result=multiply(result,child.content_local_matrix||child.local_matrix||matrix(child.transform));
        return result;
      }
      return multiply(inverse(target.world),node.world);
    }
    function bounds(target, space, strokes=true) {
      const list=nodes(), source=descriptor(target,list);
      const destination=space===null || space===getStage() ? null : descriptor(space,list);
      let box=null;
      const include=(x,y)=>{ if (!Number.isFinite(x)||!Number.isFinite(y)) throw new RangeError('Display bounds exceed the finite coordinate range.'); box=box ? {left:Math.min(box.left,x),top:Math.min(box.top,y),right:Math.max(box.right,x),bottom:Math.max(box.bottom,y)} : {left:x,top:y,right:x,bottom:y}; };
      let leaves;
      if (graph && list.__byKey) {
        leaves=[];
        const queue=[source];
        for (let qi=0; qi<queue.length; qi++) {
          const cur=queue[qi];
          leaves.push(cur);
          if (!cur.scroll_rect && cur.children?.length) {
            for (const chRef of cur.children) {
              const ch=list.__byKey.get(refKey(chRef));
              if (ch) queue.push(ch);
            }
          }
        }
      } else {
        leaves=list;
      }
      for(const leaf of leaves) {
        if(!graph&&!descendant(leaf,source,list))continue;
        // A scroll viewport replaces that subtree's reported bounds, even when
        // its content is smaller. Keep mask geometry out of this bounds rule:
        // masks affect painting/picking, not the unmasked script geometry.
        if(!graph){
          let cropped=false;
          for(let ancestor=parentNode(leaf,list);ancestor&&descendant(ancestor,source,list);ancestor=parentNode(ancestor,list))if(ancestor.scroll_rect){cropped=true;break;}
          if(cropped)continue;
        }
        if(leaf.scroll_rect){
          const rect=leaf.scroll_rect;
          const m=destination&&nodeKey(leaf)===nodeKey(destination)?identity:multiply(relative(leaf,destination,list),[1,0,0,1,rect.x,rect.y]);
          for(const [x,y]of [[0,0],[rect.width,0],[rect.width,rect.height],[0,rect.height]]){const p=point(m,x,y);include(p.x,p.y);}
          continue;
        }
        const shapes=leaf.video?[{type:'video_frame',...leaf.video}]:leaf.text?[{type:'text_field',field:leaf.text}]:leaf.owner==='bitmap'?(leaf.bitmap&&!leaf.bitmap.disposed?[{type:'bitmap_pixels',width:leaf.bitmap.width,height:leaf.bitmap.height}]:[]):leaf.fte_draws?.length?leaf.fte_draws.map(r=>({type:'fte_run',...r})):leaf.kind?[leaf.kind]:[];
        if(leaf.owner==='text_line'&&!shapes.length){const tb=getFte3D()?.textLineBounds?.(nodeProxy(leaf));if(tb)shapes.push({type:'fte_run',x:tb.x,y:tb.y,width:tb.width,font_size:tb.height/1.2});}
        const allKinds=leaf.graphics?.length?(shapes.length?[...shapes,...leaf.graphics]:leaf.graphics):shapes;
        if(!allKinds.length)continue;
        const m=relative(leaf,destination,list);
        for(const kind of allKinds) {
        const hasStrokePaint=Boolean((kind.stroke&&kind.stroke[3]>0)||kind.stroke_gradient||kind.stroke_bitmap);
        const rawStroke=kind.stroke_width||0;
        const activeStroke=strokes&&hasStrokePaint&&(Boolean(kind.stroke_hairline)||rawStroke>0);
        const strokeMode=kind.stroke_hairline?'hairline':(kind.stroke_scale_mode||'normal');
        const stroke=activeStroke&&strokeMode==='normal'?rawStroke/2:0;
        let customStroke=false,customDx=0,customDy=0;
        if(activeStroke&&strokeMode!=='normal'){
          const ws=leaf.world||m,wsx=Math.hypot(ws[0],ws[1])||1,wsy=Math.hypot(ws[2],ws[3])||1;
          const stageHalf=0.5*(strokeMode==='hairline'?1:strokeMode==='none'?rawStroke:strokeMode==='horizontal'?rawStroke*wsx:rawStroke*wsy);
          let invD=identity;if(destination){try{invD=inverse(destination.world);}catch(_){invD=identity;}}
          customDx=stageHalf*Math.hypot(invD[0],invD[2]);customDy=stageHalf*Math.hypot(invD[1],invD[3]);customStroke=true;
        }
        const corners=(x,y,w,h,ex=0,ey=0)=>{let rl=Infinity,rt=Infinity,rr=-Infinity,rb=-Infinity;for(const [px,py] of [[x,y],[x+w,y],[x+w,y+h],[x,y+h]]){const p=point(m,px,py);rl=Math.min(rl,p.x);rt=Math.min(rt,p.y);rr=Math.max(rr,p.x);rb=Math.max(rb,p.y);}include(rl-ex,rt-ey);include(rr+ex,rb+ey);};
        if(kind.type==='text_field'){const b=getText().bounds(kind.field);if(b)corners(b.left,b.top,b.right-b.left,b.bottom-b.top);}
        else if(kind.type==='fte_run')corners(kind.x,kind.y,(kind.width||kind.text.length*kind.font_size*0.6),kind.font_size*1.2);
        else if(kind.type==='bitmap_pixels'||kind.type==='video_frame')corners(0,0,kind.width,kind.height);
        else if(kind.type==='rectangle'){if(customStroke)corners(0,0,kind.width,kind.height,customDx,customDy);else corners(-stroke,-stroke,kind.width+2*stroke,kind.height+2*stroke);}
        else if(kind.type==='ellipse') {
          const center=point(m,kind.width/2,kind.height/2);
          const rx=Math.hypot(m[0]*kind.width/2,m[2]*kind.height/2)+(customStroke?customDx:stroke*Math.hypot(m[0],m[2]));
          const ry=Math.hypot(m[1]*kind.width/2,m[3]*kind.height/2)+(customStroke?customDy:stroke*Math.hypot(m[1],m[3]));
          include(center.x-rx,center.y-ry);include(center.x+rx,center.y+ry);
        } else if(kind.type==='path'||kind.type==='gradient_path'||kind.type==='painted_path') {
          const b=pathBounds(kind.commands,m);
          if(b){const dx=customStroke?customDx:stroke*Math.hypot(m[0],m[2]),dy=customStroke?customDy:stroke*Math.hypot(m[1],m[3]);include(b.left-dx,b.top-dy);include(b.right+dx,b.bottom+dy);}
        } else if(kind.type==='text') {
          kind.text.split('\n').forEach((line,i)=>corners(0,i*kind.font_size*1.2,measureText(line,kind),kind.font_size*1.2));
        }
      }
      }
      return box ? new Rectangle(box.left,box.top,box.right-box.left,box.bottom-box.top) : new Rectangle();
    }
    // Transform is bound to a Rust object identity. Returned value objects are
    // copies; concatenated/pixel coordinates use the logical stage, excluding
    // the editor/export preview's CSS zoom and browser-window mapping.
    const transformTargets=new WeakMap(),transformCache=new WeakMap();
    let transformMatrix3D=new WeakMap(),transformPerspective=new WeakMap();
    const colorNames=['redMultiplier','greenMultiplier','blueMultiplier','alphaMultiplier','redOffset','greenOffset','blueOffset','alphaOffset'];
    const identityColor={multipliers:[1,1,1,1],offsets:[0,0,0,0]};
    const colorCopy=value=>new ColorTransform(...value.multipliers,...value.offsets);
    function transformTarget(value){const target=transformTargets.get(value);if(!target)throw new TypeError('Expected a bound Transform.');descriptor(target);return target;}
    function finiteComponents(value,names){
      if(value===null||typeof value!=='object')throw new TypeError('Transform requires a geometry value object.');
      const result=names.map(name=>value[name]);
      if(!result.every(value=>typeof value==='number'&&Number.isFinite(value)))throw new RangeError('Transform components must be finite numbers.');
      return result;
    }
    class Transform {
      constructor(target){descriptor(target);transformTargets.set(this,target);Object.seal(this);}
      get matrix(){const target=transformTarget(this);if(transformMatrix3D.has(target)||getFte3D()?.getMatrix3DForDisplay?.(target)!=null)return null;const node=descriptor(target);return new Matrix(...(node.local_matrix||matrix(node.transform)));}
      set matrix(value){
        const target=transformTarget(this);
        if(value===null){transformMatrix3D.delete(target);getFte3D()?.setMatrix3DForDisplay(target,null);return;}
        const components=finiteComponents(value,['a','b','c','d','tx','ty']);
        transformMatrix3D.delete(target);
        getFte3D()?.setMatrix3DForDisplay(target,null);
        if(!player.object_set_matrix(referenceOf(target).key,JSON.stringify(components)))throw new RangeError('Runtime rejected the matrix on this display object.');
      }
      get matrix3D(){
        const target=transformTarget(this),host=getFte3D();
        if(host)return host.getMatrix3DForDisplay(target);
        const m=transformMatrix3D.get(target);
        return m?m.clone():null;
      }
      set matrix3D(value){
        const target=transformTarget(this),host=getFte3D();
        if(host){host.setMatrix3DForDisplay(target,value);return;}
        if(value===null||value===undefined){transformMatrix3D.delete(target);invalidateDisplayCaches();return;}
        const geom3d=getGeom3D();
        if(!geom3d?.Matrix3D?.__nfIs?.(value))throw new TypeError('Transform.matrix3D requires a Matrix3D or null.');
        const copy=value.clone(),raw=copy.rawData;
        transformMatrix3D.set(target,copy);
        const a=Number(raw[0]),b=Number(raw[1]),c=Number(raw[4]),d=Number(raw[5]),tx=Number(raw[12]),ty=Number(raw[13]);
        if([a,b,c,d,tx,ty].every(Number.isFinite)&&Math.abs(a*d-b*c)>1e-8){
          try{player.object_set_matrix(referenceOf(target).key,JSON.stringify([a,b,c,d,tx,ty]));}catch(_){}
        }
        invalidateDisplayCaches();
      }
      get perspectiveProjection(){
        const target=transformTarget(this),host=getFte3D();
        if(host)return host.getPerspectiveProjectionForDisplay(target);
        return transformPerspective.get(target)||null;
      }
      set perspectiveProjection(value){
        const target=transformTarget(this),host=getFte3D();
        if(host){host.setPerspectiveProjectionForDisplay(target,value);return;}
        if(value===null||value===undefined){transformPerspective.delete(target);return;}
        const geom3d=getGeom3D();
        if(!geom3d?.PerspectiveProjection?.__nfIs?.(value))throw new TypeError('Transform.perspectiveProjection requires a PerspectiveProjection or null.');
        transformPerspective.set(target,value);
      }
      get colorTransform(){return colorCopy(descriptor(transformTarget(this)).color_transform||identityColor);}
      set colorTransform(value){
        const target=transformTarget(this),components=finiteComponents(value,colorNames);
        if(!player.object_set_color_transform(referenceOf(target).key,JSON.stringify({multipliers:components.slice(0,4),offsets:components.slice(4)})))throw new RangeError('Runtime rejected the color transform on this display object.');
      }
      get concatenatedMatrix(){return new Matrix(...descriptor(transformTarget(this)).world);}
      get concatenatedColorTransform(){return colorCopy(descriptor(transformTarget(this)).concatenated_color_transform||identityColor);}
      get pixelBounds(){
        const box=bounds(transformTarget(this),null,true);
        if(box.width<=0||box.height<=0)return new Rectangle();
        const x=Math.floor(box.x),y=Math.floor(box.y);return new Rectangle(x,y,Math.ceil(box.right)-x,Math.ceil(box.bottom)-y);
      }
      getRelativeMatrix(relativeTo){const list=nodes(),node=descriptor(transformTarget(this),list),target=relativeTo===getStage()?null:descriptor(relativeTo,list);return new Matrix(...relative(node,target,list));}
      getRelativeMatrix3D(relativeTo){
        if(relativeTo===null||relativeTo===undefined)throw new TypeError('Transform.getRelativeMatrix3D requires a non-null relativeTo DisplayObject.');
        const host=getFte3D();
        if(host){const target=transformTarget(this);if(relativeTo!==getStage())descriptor(relativeTo);return host.getRelativeMatrix3D(target,relativeTo);}
        const list=nodes(),sourceTarget=transformTarget(this),node=descriptor(sourceTarget,list);
        const target=relativeTo===getStage()?null:descriptor(relativeTo,list);
        const geom3d=getGeom3D();
        if(!geom3d?.Matrix3D)throw new Error('Matrix3D service is unavailable.');
        const m=relative(node,target,list);
        const rel=new geom3d.Matrix3D([m[0],m[1],0,0,m[2],m[3],0,0,0,0,1,0,m[4],m[5],0,1]);
        const local3d=transformMatrix3D.get(sourceTarget);
        if(local3d&&nodeKey(node)===(target?nodeKey(target):''))return local3d.clone();
        return rel;
      }
    }
    Object.defineProperties(Transform,{__nfIs:{value:value=>transformTargets.has(value)},__nfInitialize:{value:()=>{throw new TypeError('Native Transform subclassing is not supported.');}}});
    function transform(target){descriptor(target);if(!transformCache.has(target))transformCache.set(target,new Transform(target));return transformCache.get(target);}
    function parentSpace(target) {const list=nodes(),node=descriptor(target,list),parent=parentNode(node,list);return parent?nodeProxy(parent):node.on_stage===false?null:getStage();}
    function children(target) {const list=nodes(),byKey=list.__byKey||indexNodes(list),parent=descriptor(target,list);return graph?parent.children.map(ref=>byKey.get(refKey(ref))).filter(Boolean):list.filter(node=>node.path.length===parent.path.length+1&&within(node.path,parent.path));}
    const containerOwners=['movie_clip','sprite','graphic','loader','text_line'];
    const spriteOwners=['movie_clip','sprite','graphic'];
    const interactiveOwners=['movie_clip','sprite','graphic','button','text','loader','text_line'];
    function requireContainer(target) {const {owner}=ownerInfo(target);if(!containerOwners.includes(owner))throw new TypeError('Child traversal requires a display container.');}
    function convert(target,value,toGlobal) {
      if(!value || !Number.isFinite(value.x)||!Number.isFinite(value.y))throw new TypeError('Coordinate conversion requires finite point.x and point.y.');
      const m=descriptor(target).world,p=point(toGlobal?m:inverse(m),value.x,value.y);return new Point(p.x,p.y);
    }
    function textKind(target) {
      const node=descriptor(target);
      if(node.owner!=='text')throw new TypeError('This operation requires an authored TextField.');
      return node.kind;
    }
    function writeText(target,value) {
      textKind(target);
      if(typeof value!=='string')throw new TypeError('Plain TextField text currently requires a string. Convert primitive values explicitly with String().');
      // Rust strings cannot retain lone UTF-16 surrogates. Reject before the
      // WASM string encoder can silently replace one with U+FFFD.
      for(let i=0;i<value.length;i++) {
        const unit=value.charCodeAt(i);
        if(unit>=0xd800&&unit<=0xdbff){const low=value.charCodeAt(++i);if(!(low>=0xdc00&&low<=0xdfff))throw new RangeError('TextField edits must preserve complete Unicode characters; split-surrogate text is not supported.');}
        else if(unit>=0xdc00&&unit<=0xdfff)throw new RangeError('TextField edits must preserve complete Unicode characters; split-surrogate text is not supported.');
      }
      const normalized=value.replace(/\r\n?|\n/g,'\n');
      if(!invoke(target,'set_text',normalized))throw new RangeError('Runtime text must fit within 1048576 UTF-8 bytes on a live TextField.');
    }
    function lineText(target,index) {
      const lines=textValue(textKind(target).text).split('\r');
      if(!Number.isInteger(index)||index<0||index>=lines.length)throw new RangeError('TextField line index is outside the unwrapped text.');
      return lines[index]+(index<lines.length-1?'\r':'');
    }
    const graphicsCache=new WeakMap(),graphicsTargets=new WeakMap(),as2GradientHelpers=new WeakMap();
    function graphics(target) {
      ownerInfo(target);
      if(graphicsCache.has(target))return graphicsCache.get(target);
      const number=(value,name)=>{if(typeof value!=='number'||!Number.isFinite(value))throw new TypeError(`Graphics ${name} must be a finite number.`);return value;};
      const rgb=value=>{if(!Number.isInteger(value)||value<0||value>0xffffff)throw new RangeError('Graphics color requires an RGB integer from 0 through 0xffffff.');return value;};
      const opacity=value=>{number(value,'alpha');if(value<0||value>1)throw new RangeError('Graphics alpha requires 0 through 1.');return value;};
      const apply=op=>{
        ownerInfo(target);
        const k=referenceOf(target).key;
        let st=graphicsDrawStates.get(k);
        if(!st){st={inFill:false,lineStyle:null,linePaint:null,penX:0,penY:0};graphicsDrawStates.set(k,st);}
        let q=pendingGraphicsOps.get(k);
        if(!q){q=[];pendingGraphicsOps.set(k,q);}
        if(op.op==='clear'){
          q.length=0;
          st.inFill=false;
          st.lineStyle=null;
          st.linePaint=null;
          st.penX=0;
          st.penY=0;
        }else if(op.op==='begin_fill'||op.op==='begin_gradient_fill'||op.op==='begin_bitmap_fill'){
          st.inFill=true;
        }else if(op.op==='end_fill'){
          st.inFill=false;
        }else if(op.op==='line_style'){
          st.lineStyle=op;
          st.linePaint=null;
        }else if(op.op==='line_gradient_style'||op.op==='line_bitmap_style'){
          st.linePaint=op;
        }else if(op.op==='move_to'||op.op==='line_to'||op.op==='curve_to'||op.op==='cubic_curve_to'){
          st.penX=op.x;
          st.penY=op.y;
        }
        q.push(op);
        if(q.length>=GRAPHICS_CHUNK_THRESHOLD&&!st.inFill&&(op.op==='end_fill'||op.op==='clear'||op.op==='draw_rect'||op.op==='draw_round_rect'||op.op==='draw_round_rect_complex'||op.op==='draw_ellipse'||op.op==='draw_path'||op.op==='line_style'||op.op==='move_to')){
          flushTargetGraphics(k);
        }else if(q.length>=GRAPHICS_CHUNK_THRESHOLD&&!st.inFill&&(op.op==='line_to'||op.op==='curve_to'||op.op==='cubic_curve_to')){
          const resumeX=st.penX,resumeY=st.penY;
          flushTargetGraphics(k);
          const nextQ=[{op:'move_to',x:resumeX,y:resumeY}];
          pendingGraphicsOps.set(k,nextQ);
        }
        snapshotCache=null;
        nodesCache=null;
        player.__nfRawSnapshot=null;
      };
      const rectangle=(op,x,y,width,height)=>apply({op,x:number(x,'x'),y:number(y,'y'),width:number(width,'width'),height:number(height,'height')});
      // AIR Graphics/GraphicsPathCommand and the Adobe AS2 MovieClip reference
      // define stop ranges, the 1638.4 gradient square and WIDE_* dummy pairs.
      const gradient=(kind,colors,alphas,ratios,matrix=null,spreadMethod='pad',interpolationMethod='rgb',focalPointRatio=0,allowLegacyMatrix=false)=>{
        if(kind!=='linear'&&kind!=='radial')throw new TypeError('Graphics gradient type requires linear or radial.');
        const spread=spreadMethod??'pad';
        if(!['pad','reflect','repeat'].includes(spread))throw new TypeError("Graphics gradient spread requires 'pad', 'reflect' or 'repeat'.");
        const interp=interpolationMethod??'rgb';
        if(!['rgb','linearRGB'].includes(interp))throw new TypeError("Graphics gradient interpolation requires 'rgb' or 'linearRGB'.");
        const stops=graphicsNumbers(colors,'colors',15).map(rgb),alpha=graphicsNumbers(alphas,'alphas',15).map(value=>Math.max(0,Math.min(1,value))),positions=graphicsNumbers(ratios,'ratios',15);
        if(stops.length===0||stops.length!==alpha.length||stops.length!==positions.length)throw new RangeError('Graphics gradients require matching colors, alphas and ratios with 1 through 15 stops.');
        for(let i=0;i<positions.length;i++)if(!Number.isInteger(positions[i])||positions[i]<0||positions[i]>255||(i>0&&positions[i]<positions[i-1]))throw new RangeError('Graphics gradient ratios require nondecreasing integers from 0 through 255.');
        let components;
        if(matrix===null||matrix===undefined){
          components=[...identity];
        }else if(Matrix.__nfIs(matrix)){
          components=['a','b','c','d','tx','ty'].map(key=>number(matrix[key],`matrix.${key}`));
        }else if(allowLegacyMatrix&&typeof matrix==='object'){
          if(matrix.matrixType==='box'){
            const bx=number(matrix.x,'matrix.x'),by=number(matrix.y,'matrix.y'),bw=number(matrix.w,'matrix.w'),bh=number(matrix.h,'matrix.h'),br=number(matrix.r??0,'matrix.r');
            const sx=bw/1638.4,sy=bh/1638.4,c=Math.cos(br),s=Math.sin(br);
            components=[c*sx,s*sy,-s*sx,c*sy,bx+bw/2,by+bh/2];
          }else if('tx' in matrix&&'ty' in matrix){
            components=['a','b','c','d','tx','ty'].map(key=>number(matrix[key],`matrix.${key}`));
          }else if('e' in matrix&&'g' in matrix&&'h' in matrix){
            const a=number(matrix.a,'matrix.a'),b=number(matrix.b,'matrix.b'),d=number(matrix.d,'matrix.d'),e=number(matrix.e,'matrix.e'),g=number(matrix.g,'matrix.g'),h=number(matrix.h,'matrix.h');
            components=[a/1638.4,b/1638.4,d/1638.4,e/1638.4,g+0.5*a+0.5*d,h+0.5*b+0.5*e];
          }else{
            throw new TypeError('AS2 gradient matrix requires a Matrix, {matrixType:"box",x,y,w,h,r}, {a,b,c,d,tx,ty} or 3x3 {a,b,c,d,e,f,g,h,i}.');
          }
        }else{
          throw new TypeError('Graphics gradient matrix requires flash.geom.Matrix or null.');
        }
        return {kind,colors:stops,alphas:alpha,ratios:positions,matrix:components,spread_method:spread,interpolation_method:interp,focal_point_ratio:Math.max(-1,Math.min(1,number(focalPointRatio,'focalPointRatio')))};
      };
      const drawPath=(commands,data,winding='evenOdd')=>{
        if(winding!=='evenOdd'&&winding!=='nonZero')throw new TypeError('Graphics.drawPath winding requires evenOdd or nonZero.');
        const codes=graphicsNumbers(commands,'commands',100000,true),values=graphicsNumbers(data,'data',600000,true),path=[];
        let cursor=0;
        const next=()=>{if(cursor>=values.length)throw new RangeError('Graphics.drawPath data ends before all command coordinates.');return values[cursor++];};
        for(const code of codes) {
          switch(code) {
            case 0:break;
            case 1:case 2:path.push({op:code===1?'move_to':'line_to',x:next(),y:next()});break;
            case 3:path.push({op:'quadratic_to',cx:next(),cy:next(),x:next(),y:next()});break;
            case 4:case 5:next();next();path.push({op:code===4?'move_to':'line_to',x:next(),y:next()});break;
            case 6:path.push({op:'cubic_to',cx1:next(),cy1:next(),cx2:next(),cy2:next(),x:next(),y:next()});break;
            default:throw new TypeError(`Graphics.drawPath command ${code} is unsupported; use GraphicsPathCommand constants 0 through 6.`);
          }
        }
        if(cursor!==values.length)throw new RangeError('Graphics.drawPath has unused coordinate data; provide exactly the command data.');
        apply({op:'draw_path',commands:path,fill_rule:winding==='evenOdd'?'evenodd':'nonzero'});
      };
      const methods={
        clear:()=>apply({op:'clear'}),
        beginFill:(color,alpha=1)=>apply({op:'begin_fill',color:rgb(color),alpha:opacity(alpha)}),
        beginBitmapFill:(bitmap,matrix=null,repeat=true,smoothing=false)=>{
          const bitmapHost=getBitmap();if(!bitmapHost)throw new Error('Bitmap runtime is missing. Re-export this project.');
          const pixelRef=bitmapHost.refOf(bitmap);
          if(matrix!==null&&!Matrix.__nfIs(matrix))throw new TypeError('Graphics.beginBitmapFill matrix requires flash.geom.Matrix or null.');
          if(typeof repeat!=='boolean'||typeof smoothing!=='boolean')throw new TypeError('Graphics.beginBitmapFill repeat and smoothing require Booleans.');
          const components=matrix===null?[...identity]:['a','b','c','d','tx','ty'].map(key=>number(matrix[key],`matrix.${key}`));
          apply({op:'begin_bitmap_fill',bitmap:{pixel_ref:pixelRef,matrix:components,repeat,smoothing}});
        },
        beginGradientFill:(type,colors,alphas,ratios,matrix=null,spreadMethod='pad',interpolationMethod='rgb',focalPointRatio=0)=>apply({op:'begin_gradient_fill',gradient:gradient(type,colors,alphas,ratios,matrix,spreadMethod,interpolationMethod,focalPointRatio,false)}),
        beginShaderFill:(shader,matrix=null)=>{
          const host=getFte3D();if(!host)throw new Error('Shader runtime is missing.');
          const bmp=host.rasterizeShaderToBitmapData(shader);
          methods.beginBitmapFill(bmp,matrix,true,false);
        },
        lineGradientStyle:(type,colors,alphas,ratios,matrix=null,spreadMethod='pad',interpolationMethod='rgb',focalPointRatio=0)=>apply({op:'line_gradient_style',gradient:gradient(type,colors,alphas,ratios,matrix,spreadMethod,interpolationMethod,focalPointRatio,false)}),
        lineShaderStyle:(shader,matrix=null)=>{
          const host=getFte3D();if(!host)throw new Error('Shader runtime is missing.');
          const bmp=host.rasterizeShaderToBitmapData(shader);
          methods.lineBitmapStyle(bmp,matrix,true,false);
        },
        lineBitmapStyle:(bitmap,matrix=null,repeat=true,smooth=false)=>{
          const bitmapHost=getBitmap();if(!bitmapHost)throw new Error('Bitmap runtime is missing. Re-export this project.');
          const pixelRef=bitmapHost.refOf(bitmap);
          if(matrix!==null&&!Matrix.__nfIs(matrix))throw new TypeError('Graphics.lineBitmapStyle matrix requires flash.geom.Matrix or null.');
          if(typeof repeat!=='boolean'||typeof smooth!=='boolean')throw new TypeError('Graphics.lineBitmapStyle repeat and smooth require Booleans.');
          const components=matrix===null?[...identity]:['a','b','c','d','tx','ty'].map(key=>number(matrix[key],`matrix.${key}`));
          apply({op:'line_bitmap_style',bitmap:{pixel_ref:pixelRef,matrix:components,repeat,smoothing:smooth}});
        },
        endFill:()=>apply({op:'end_fill'}),
        lineStyle:(width=NaN,color=0,alpha=1,pixelHinting=false,scaleMode='normal',caps=null,joints=null,miterLimit=3)=>{
          if(typeof pixelHinting!=='boolean')throw new TypeError('Graphics.lineStyle pixelHinting requires a Boolean.');
          if(scaleMode!==null&&!['normal','none','vertical','horizontal'].includes(scaleMode)){const err=new RangeError(`Graphics.lineStyle scaleMode is invalid: '${scaleMode}'.`);err.name='ArgumentError';throw err;}
          if(caps!==null&&!['none','round','square'].includes(caps)){const err=new RangeError(`Graphics.lineStyle caps is invalid: '${caps}'.`);err.name='ArgumentError';throw err;}
          if(joints!==null&&!['round','bevel','miter'].includes(joints)){const err=new RangeError(`Graphics.lineStyle joints is invalid: '${joints}'.`);err.name='ArgumentError';throw err;}
          const clampedMiter=Math.max(1,Math.min(255,number(miterLimit,'miterLimit')));
          if(width!==undefined&&!Number.isNaN(width)){number(width,'thickness');if(width<0||width>255)throw new RangeError('Graphics thickness requires 0 through 255.');}
          apply({op:'line_style',width:width===undefined||Number.isNaN(width)?null:width,color:rgb(color),alpha:opacity(alpha),pixel_hinting:pixelHinting,scale_mode:scaleMode??'normal',caps:caps??'round',joints:joints??'round',miter_limit:clampedMiter});
        },
        moveTo:(x,y)=>apply({op:'move_to',x:number(x,'x'),y:number(y,'y')}),
        lineTo:(x,y)=>apply({op:'line_to',x:number(x,'x'),y:number(y,'y')}),
        curveTo:(cx,cy,x,y)=>apply({op:'curve_to',cx:number(cx,'controlX'),cy:number(cy,'controlY'),x:number(x,'x'),y:number(y,'y')}),
        cubicCurveTo:(cx1,cy1,cx2,cy2,x,y)=>apply({op:'cubic_curve_to',cx1:number(cx1,'controlX1'),cy1:number(cy1,'controlY1'),cx2:number(cx2,'controlX2'),cy2:number(cy2,'controlY2'),x:number(x,'x'),y:number(y,'y')}),
        drawRect:(x,y,width,height)=>rectangle('draw_rect',x,y,width,height),
        drawRoundRect:(x,y,width,height,ellipseWidth,ellipseHeight=NaN)=>apply({op:'draw_round_rect',x:number(x,'x'),y:number(y,'y'),width:number(width,'width'),height:number(height,'height'),ellipse_width:number(ellipseWidth,'ellipseWidth'),ellipse_height:number(Number.isNaN(ellipseHeight)?ellipseWidth:ellipseHeight,'ellipseHeight')}),
        // NeoFlash convenience extension, not a native Flash Graphics method:
        // four corner radii in the Flex/OpenFL ordering (bottom-left before right).
        drawRoundRectComplex:(x,y,width,height,topLeftRadius,topRightRadius,bottomLeftRadius,bottomRightRadius)=>apply({op:'draw_round_rect_complex',x:number(x,'x'),y:number(y,'y'),width:number(width,'width'),height:number(height,'height'),top_left_radius:number(topLeftRadius,'topLeftRadius'),top_right_radius:number(topRightRadius,'topRightRadius'),bottom_left_radius:number(bottomLeftRadius,'bottomLeftRadius'),bottom_right_radius:number(bottomRightRadius,'bottomRightRadius')}),
        drawPath,
        drawTriangles:(vertices,indices=null,uvtData=null,culling='none')=>{
          if(!['none','positive','negative'].includes(culling)){const err=new RangeError(`Graphics.drawTriangles culling is invalid: '${culling}'.`);err.name='ArgumentError';throw err;}
          const verts=graphicsNumbers(vertices,'vertices',600000,true);
          if(verts.length%2!==0){const err=new RangeError('Graphics.drawTriangles vertices length must be even.');err.name='ArgumentError';throw err;}
          const vertCount=verts.length>>>1;
          let inds;
          if(indices===null||indices===undefined){
            if(vertCount%3!==0){const err=new RangeError('Graphics.drawTriangles unindexed vertices must be a multiple of 3 points.');err.name='ArgumentError';throw err;}
            inds=Array.from({length:vertCount},(_,i)=>i);
          }else{
            inds=graphicsNumbers(indices,'indices',300000,true);
            if(inds.length%3!==0){const err=new RangeError('Graphics.drawTriangles indices length must be a multiple of 3.');err.name='ArgumentError';throw err;}
            for(let i=0;i<inds.length;i++)if(!Number.isInteger(inds[i])||inds[i]<0||inds[i]>=vertCount)throw new RangeError(`Graphics.drawTriangles index ${inds[i]} is out of bounds.`);
          }
          if(uvtData!==null&&uvtData!==undefined){
            const uvts=graphicsNumbers(uvtData,'uvtData',900000,true);
            if(uvts.length!==vertCount*2&&uvts.length!==vertCount*3){const err=new RangeError('Graphics.drawTriangles uvtData must supply 2 or 3 numbers per vertex.');err.name='ArgumentError';throw err;}
          }
          const triCommands=[];
          for(let i=0;i<inds.length;i+=3){
            const i0=inds[i]*2,i1=inds[i+1]*2,i2=inds[i+2]*2;
            const x0=verts[i0],y0=verts[i0+1],x1=verts[i1],y1=verts[i1+1],x2=verts[i2],y2=verts[i2+1];
            const cross=(x1-x0)*(y2-y0)-(y1-y0)*(x2-x0);
            if(culling==='positive'&&cross<=0)continue;
            if(culling==='negative'&&cross>=0)continue;
            triCommands.push({op:'move_to',x:x0,y:y0},{op:'line_to',x:x1,y:y1},{op:'line_to',x:x2,y:y2},{op:'line_to',x:x0,y:y0});
          }
          if(triCommands.length)apply({op:'draw_path',commands:triCommands,fill_rule:'nonzero'});
        },
        drawGraphicsData:graphicsData=>{
          ownerInfo(target);
          if(!graphicsData||typeof graphicsData[Symbol.iterator]!=='function')throw new TypeError('Graphics.drawGraphicsData requires a Vector.<IGraphicsData>.');
          for(const item of graphicsData){
            if(!IGraphicsData.__nfIs(item))throw new TypeError('Graphics.drawGraphicsData elements must implement IGraphicsData.');
            if(GraphicsSolidFill.__nfIs(item))methods.beginFill(item.color,item.alpha);
            else if(GraphicsGradientFill.__nfIs(item))methods.beginGradientFill(item.type,item.colors,item.alphas,item.ratios,item.matrix,item.spreadMethod,item.interpolationMethod,item.focalPointRatio);
            else if(GraphicsBitmapFill.__nfIs(item))methods.beginBitmapFill(item.bitmapData,item.matrix,item.repeat,item.smooth);
            else if(getFte3D()?.GraphicsShaderFill?.__nfIs(item))methods.beginShaderFill(item.shader,item.matrix);
            else if(GraphicsEndFill.__nfIs(item))methods.endFill();
            else if(GraphicsStroke.__nfIs(item)){
              if(item.fill===null||item.fill===undefined||Number.isNaN(item.thickness)){
                methods.lineStyle(NaN);
              }else if(GraphicsSolidFill.__nfIs(item.fill)){
                methods.lineStyle(item.thickness,item.fill.color,item.fill.alpha,item.pixelHinting,item.scaleMode,item.caps,item.joints,item.miterLimit);
              }else if(GraphicsGradientFill.__nfIs(item.fill)){
                methods.lineStyle(item.thickness,0,1,item.pixelHinting,item.scaleMode,item.caps,item.joints,item.miterLimit);
                methods.lineGradientStyle(item.fill.type,item.fill.colors,item.fill.alphas,item.fill.ratios,item.fill.matrix,item.fill.spreadMethod,item.fill.interpolationMethod,item.fill.focalPointRatio);
              }else if(GraphicsBitmapFill.__nfIs(item.fill)){
                methods.lineStyle(item.thickness,0,1,item.pixelHinting,item.scaleMode,item.caps,item.joints,item.miterLimit);
                methods.lineBitmapStyle(item.fill.bitmapData,item.fill.matrix,item.fill.repeat,item.fill.smooth);
              }else if(getFte3D()?.GraphicsShaderFill?.__nfIs(item.fill)){
                methods.lineStyle(item.thickness,0,1,item.pixelHinting,item.scaleMode,item.caps,item.joints,item.miterLimit);
                methods.lineShaderStyle(item.fill.shader,item.fill.matrix);
              }else{
                throw new TypeError('GraphicsStroke.fill must implement IGraphicsFill or be null.');
              }
            }else if(GraphicsPath.__nfIs(item)){
              if(item.commands&&item.data)methods.drawPath(item.commands,item.data,item.winding);
            }else if(GraphicsTrianglePath.__nfIs(item)){
              if(item.vertices)methods.drawTriangles(item.vertices,item.indices,item.uvtData,item.culling);
            }
          }
        },
        readGraphicsData:(recurse=true)=>{
          const list=nodes(),source=descriptor(target,list),items=[];
          const toFill=(rgbaArr,grad,bmp)=>{
            if(bmp&&getBitmap())return new GraphicsBitmapFill(getBitmap().fromRef(bmp.pixel_ref),new Matrix(...bmp.matrix),Boolean(bmp.repeat),Boolean(bmp.smoothing));
            if(grad){
              const colors=grad.stops.map(s=>((s.color[0]<<16)|(s.color[1]<<8)|s.color[2])>>>0);
              const alphas=grad.stops.map(s=>s.color[3]/255);
              const ratios=grad.stops.map(s=>s.ratio);
              const spread=grad.spread==='reflect'?'reflect':grad.spread==='repeat'?'repeat':'pad';
              const interp=grad.linear_rgb?'linearRGB':'rgb';
              return new GraphicsGradientFill(grad.kind,colors,alphas,ratios,new Matrix(...grad.matrix),spread,interp,grad.focal_point_ratio||0);
            }
            if(rgbaArr&&rgbaArr[3]>0)return new GraphicsSolidFill(((rgbaArr[0]<<16)|(rgbaArr[1]<<8)|rgbaArr[2])>>>0,rgbaArr[3]/255);
            return null;
          };
          for(const leaf of list){
            if(recurse?!descendant(leaf,source,list):nodeKey(leaf)!==nodeKey(source))continue;
            const m=nodeKey(leaf)===nodeKey(source)?identity:relative(leaf,source,list);
            const tx=(x,y)=>{const p=point(m,x,y);return [p.x,p.y];};
            const shapes=[...(leaf.kind?[leaf.kind]:[]),...(leaf.graphics||[])];
            for(const kind of shapes){
              if(!['rectangle','ellipse','path','gradient_path','painted_path'].includes(kind.type))continue;
              const cmds=[],coords=[];
              if(kind.type==='rectangle'){
                const [x0,y0]=tx(0,0),[x1,y1]=tx(kind.width,0),[x2,y2]=tx(kind.width,kind.height),[x3,y3]=tx(0,kind.height);
                cmds.push(1,2,2,2,2);coords.push(x0,y0,x1,y1,x2,y2,x3,y3,x0,y0);
              }else if(kind.type==='ellipse'){
                const rx=kind.width/2,ry=kind.height/2,cx=rx,cy=ry,k=0.5522847498307936;
                const p0=tx(cx+rx,cy),c1=tx(cx+rx,cy+k*ry),c2=tx(cx+k*rx,cy+ry),p1=tx(cx,cy+ry);
                const c3=tx(cx-k*rx,cy+ry),c4=tx(cx-rx,cy+k*ry),p2=tx(cx-rx,cy);
                const c5=tx(cx-rx,cy-k*ry),c6=tx(cx-k*rx,cy-ry),p3=tx(cx,cy-ry);
                const c7=tx(cx+k*rx,cy-ry),c8=tx(cx+rx,cy-k*ry);
                cmds.push(1,6,6,6,6);
                coords.push(...p0,...c1,...c2,...p1,...c3,...c4,...p2,...c5,...c6,...p3,...c7,...c8,...p0);
              }else{
                let start=[0,0];
                for(const c of kind.commands||[]){
                  if(c.op==='move_to'){const p=tx(c.x,c.y);start=p;cmds.push(1);coords.push(p[0],p[1]);}
                  else if(c.op==='line_to'){const p=tx(c.x,c.y);cmds.push(2);coords.push(p[0],p[1]);}
                  else if(c.op==='quadratic_to'){const cp=tx(c.cx,c.cy),p=tx(c.x,c.y);cmds.push(3);coords.push(cp[0],cp[1],p[0],p[1]);}
                  else if(c.op==='cubic_to'){const c1=tx(c.cx1,c.cy1),c2=tx(c.cx2,c.cy2),p=tx(c.x,c.y);cmds.push(6);coords.push(c1[0],c1[1],c2[0],c2[1],p[0],p[1]);}
                  else if(c.op==='close'){cmds.push(2);coords.push(start[0],start[1]);}
                }
              }
              if(!cmds.length)continue;
              const hasStroke=Boolean(kind.stroke_hairline)||kind.stroke_width>0;
              const strokeFill=hasStroke?toFill(kind.stroke,kind.stroke_gradient,kind.stroke_bitmap):null;
              const fillObj=toFill(kind.fill,kind.fill_gradient,kind.fill_bitmap);
              if(strokeFill)items.push(new GraphicsStroke(kind.stroke_hairline?0:kind.stroke_width,Boolean(kind.stroke_pixel_hinting),kind.stroke_scale_mode||'normal',kind.stroke_caps||'round',kind.stroke_joints||'round',kind.stroke_miter_limit??3,strokeFill));
              if(fillObj)items.push(fillObj);
              const winding=kind.fill_rule==='evenodd'?'evenOdd':'nonZero';
              items.push(new GraphicsPath(graphicsVectors.intVector(cmds),graphicsVectors.numberVector(coords),winding));
              if(fillObj)items.push(new GraphicsEndFill());
              if(strokeFill)items.push(new GraphicsStroke(NaN));
            }
          }
          return graphicsVectors.dataVector(items);
        },
        copyFrom:source=>{const owner=graphicsTargets.get(source);if(!owner)throw new TypeError('Graphics.copyFrom requires a Graphics facade from the same player.');flushGraphics();ownerInfo(target);ownerInfo(owner);player.graphics_copy_from(referenceOf(target).key,referenceOf(owner).key);},
        drawEllipse:(x,y,width,height)=>rectangle('draw_ellipse',x,y,width,height),
        drawCircle:(x,y,radius)=>{number(radius,'radius');if(radius<0)throw new RangeError('Graphics radius must be nonnegative.');rectangle('draw_ellipse',number(x,'x')-radius,number(y,'y')-radius,radius*2,radius*2);},
      };
      const facade=new Proxy(Object.freeze(methods),{get:(target,name)=>{if(typeof name==='symbol'||name==='then')return undefined;if(Object.hasOwn(target,name))return target[name];throw new TypeError(`Graphics.${name} is not implemented in the path/gradient profile; bitmap/shader fills, triangles and graphics-data objects remain unsupported.`);},set:()=>{throw new TypeError('Graphics members are read-only.');}});
      as2GradientHelpers.set(facade,(opName,type,colors,alphas,ratios,matrix=null,spreadMethod='pad',interpolationMethod='RGB',focalPointRatio=0)=>{
        const normInterp=typeof interpolationMethod==='string'&&interpolationMethod.toLowerCase()==='linearrgb'?'linearRGB':interpolationMethod==='RGB'?'rgb':interpolationMethod;
        apply({op:opName,gradient:gradient(type,colors,graphicsNumbers(alphas,'AS2 alphas',15).map(alpha=>alpha/100),ratios,matrix,spreadMethod??'pad',normInterp,focalPointRatio,true)});
      });
      directNativeMethods.add(facade);graphicsInstances.add(facade);graphicsTargets.set(facade,target);graphicsCache.set(target,facade);return facade;
    }
    function mutate(operation,deliver=true) {
      const packet=JSON.parse(player.display_mutate(JSON.stringify(operation)));
      if(deliver)onMutation(packet.events); // captured routes survive the completed reparent/removal
      return packet.events;
    }
    function containerMethods(target) {
      const ref=()=>{requireContainer(target);return referenceOf(target).objectRef;};
      const childRef=child=>{ownerInfo(child);return referenceOf(child).objectRef;};
      return {
        addChild:child=>{mutate({op:'add',parent:ref(),child:childRef(child),index:null});return child;},
        addChildAt:(child,index)=>{if(!Number.isInteger(index)||index<0)throw new RangeError('Child index requires a nonnegative integer.');mutate({op:'add',parent:ref(),child:childRef(child),index});return child;},
        removeChild:child=>{mutate({op:'remove',parent:ref(),child:childRef(child)});return child;},
        removeChildAt:index=>{const child=methods(target).getChildAt(index);mutate({op:'remove',parent:ref(),child:childRef(child)});return child;},
        removeChildren:(...args)=>{
          if(args.length>2)throw new TypeError('removeChildren accepts beginIndex and endIndex only.');
          const begin=args.length?args[0]:0,end=args.length>1?args[1]:2147483647;
          if(![begin,end].every(value=>typeof value==='number'&&Number.isInteger(value)&&value>=-2147483648&&value<=2147483647))throw new RangeError('removeChildren indices require primitive signed 32-bit integers.');
          requireContainer(target);
          if(typeof player.object_remove_children_targets==='function'){
            let selected;
            try{selected=JSON.parse(player.object_remove_children_targets(referenceOf(target).key,begin,end));}
            catch(error){throw error instanceof Error?error:new RangeError(String(error));}
            const parentRef=ref();
            for(const childRefObj of selected){
              const childProxy=proxyForRef(childRefObj);
              if(!alive(target)||!alive(childProxy)||parentSpace(childProxy)!==target)continue;
              mutate({op:'remove',parent:parentRef,child:childRefObj});
            }
            return;
          }
          if(typeof player.object_remove_children!=='function')throw new Error('Rust removeChildren services are unavailable; rebuild and re-export this project.');
          let packet;
          try{packet=JSON.parse(player.object_remove_children(referenceOf(target).key,begin,end));}
          catch(error){throw error instanceof Error?error:new Error(String(error),{cause:error});}
          onMutation(packet.events);
        },
        stopAllMovieClips:(...args)=>{
          if(args.length)throw new TypeError('stopAllMovieClips accepts no arguments.');
          requireContainer(target);
          if(typeof player.object_stop_all_movie_clips!=='function')throw new Error('Rust stopAllMovieClips services are unavailable; rebuild and re-export this project.');
          try{player.object_stop_all_movie_clips(referenceOf(target).key);}
          catch(error){throw error instanceof Error?error:new Error(String(error),{cause:error});}
        },
        setChildIndex:(child,index)=>{if(!Number.isInteger(index)||index<0)throw new RangeError('Child index requires a nonnegative integer.');mutate({op:'set_index',parent:ref(),child:childRef(child),index});},
        swapChildren:(first,second)=>{mutate({op:'swap',parent:ref(),first:childRef(first),second:childRef(second)});},
        swapChildrenAt:(first,second)=>{const api=methods(target);mutate({op:'swap',parent:ref(),first:childRef(api.getChildAt(first)),second:childRef(api.getChildAt(second))});},
      };
    }
    const stageRefs=()=>graph&&typeof player.stage_children_json==='function'?JSON.parse(player.stage_children_json()):[];
    function stageMutate(operation){
      if(!graph||typeof player.stage_mutate!=='function')throw new Error('Stage display-list mutation requires the shared runtime graph.');
      let packet;
      try{packet=JSON.parse(player.stage_mutate(JSON.stringify(operation)));}
      catch(error){
        const err=error instanceof Error?error:new RangeError(String(error));
        if(/not a direct child|cannot be added/i.test(err.message))err.name='ArgumentError';
        throw err;
      }
      onMutation(packet.events);
      return packet.events;
    }
    const stageContainer={
      numChildren:()=>stageRefs().length,
      addChild(child){
        if(child===getStage()){const err=new RangeError('Stage cannot be added as a child of itself.');err.name='ArgumentError';throw err;}
        descriptor(child);stageMutate({op:'add',child:referenceOf(child).objectRef,index:null});return child;
      },
      addChildAt(child,index){
        if(child===getStage()){const err=new RangeError('Stage cannot be added as a child of itself.');err.name='ArgumentError';throw err;}
        if(!Number.isInteger(index)||index<0)throw new RangeError('Child index requires a nonnegative integer.');
        descriptor(child);stageMutate({op:'add',child:referenceOf(child).objectRef,index});return child;
      },
      removeChild(child){
        descriptor(child);stageMutate({op:'remove',child:referenceOf(child).objectRef});return child;
      },
      removeChildAt(index){
        const child=stageContainer.getChildAt(index);stageMutate({op:'remove',child:referenceOf(child).objectRef});return child;
      },
      getChildAt(index){
        const refs=stageRefs();
        if(!Number.isInteger(index)||index<0||index>=refs.length)throw new RangeError('Child index is outside Stage.');
        return proxyForRef(refs[index]);
      },
      getChildByName(name){
        const wanted=String(name),list=nodes();
        for(const ref of stageRefs()){
          const k=refKey(ref),node=list.find(n=>nodeKey(n)===k);
          if(node&&node.name===wanted)return proxyForRef(ref);
        }
        return null;
      },
      getChildIndex(child){
        descriptor(child);
        const k=referenceOf(child).key,idx=stageRefs().findIndex(ref=>refKey(ref)===k);
        if(idx<0){const err=new RangeError('Object is not a direct child of Stage.');err.name='ArgumentError';throw err;}
        return idx;
      },
      setChildIndex(child,index){
        if(!Number.isInteger(index)||index<0)throw new RangeError('Child index requires a nonnegative integer.');
        descriptor(child);stageMutate({op:'set_index',child:referenceOf(child).objectRef,index});
      },
      swapChildren(first,second){
        descriptor(first);descriptor(second);
        stageMutate({op:'swap',first:referenceOf(first).objectRef,second:referenceOf(second).objectRef});
      },
      swapChildrenAt(first,second){
        const a=stageContainer.getChildAt(first),b=stageContainer.getChildAt(second);
        stageMutate({op:'swap',first:referenceOf(a).objectRef,second:referenceOf(b).objectRef});
      },
      contains(child){
        if(child===getStage())return true;
        return descriptor(child).on_stage!==false;
      },
      getObjectsUnderPoint(pt){
        if(!Point.__nfIs(pt))throw new TypeError('Stage.getObjectsUnderPoint requires a flash.geom.Point.');
        const px=Number(pt.x),py=Number(pt.y);
        if(!Number.isFinite(px)||!Number.isFinite(py))return [];
        const snap=snapshot(),list=snap.objects,matches=[];
        for(const node of list){
          if(node.on_stage===false||node.effective_visible===false)continue;
          if(node.clip_ids?.length&&clipsContain&&!clipsContain(snap,node.clip_ids,px,py))continue;
          if(leafHit(node,px,py)&&!isNodeInaccessible(node,list))matches.push(nodeProxy(node));
        }
        return matches;
      },
      areInaccessibleObjectsUnderPoint(pt){
        if(!Point.__nfIs(pt))throw new TypeError('Stage.areInaccessibleObjectsUnderPoint requires a flash.geom.Point.');
        const px=Number(pt.x),py=Number(pt.y);
        if(!Number.isFinite(px)||!Number.isFinite(py))return false;
        const snap=snapshot(),list=snap.objects;
        for(const node of list){
          if(node.on_stage===false||node.effective_visible===false)continue;
          if(node.clip_ids?.length&&clipsContain&&!clipsContain(snap,node.clip_ids,px,py))continue;
          if(leafHit(node,px,py)&&isNodeInaccessible(node,list))return true;
        }
        return false;
      },
      contentSize(){
        let box=null;
        for(const ref of stageRefs()){
          const r=bounds(proxyForRef(ref),null,true);
          if(r.width<=0&&r.height<=0)continue;
          const next={left:r.x,top:r.y,right:r.x+r.width,bottom:r.y+r.height};
          box=box?{left:Math.min(box.left,next.left),top:Math.min(box.top,next.top),right:Math.max(box.right,next.right),bottom:Math.max(box.bottom,next.bottom)}:next;
        }
        return box?{width:box.right-box.left,height:box.bottom-box.top}:{width:0,height:0};
      },
    };
    function legacyDepth(value) {
      if(!Number.isInteger(value)||value<0||value>1048575)throw new RangeError('AS2 runtime depth requires an integer from 0 through 1048575.');
      return value;
    }
    function swapDepth(value) {
      if(!Number.isInteger(value)||value<-16384||value>1048575)throw new RangeError('AS2 swapDepths depth requires an integer from -16384 through 1048575.');
      return value;
    }
    function pruneDeadHostFields(retiredRefs=null) {
      const th=getText?.(),as2Th=getAS2Text?.(),sh=getStageHost?.();
      if(Array.isArray(retiredRefs)){
        for(const r of retiredRefs){
          const rk=typeof r==='string'?r:JSON.stringify(r);
          pendingGraphicsOps.delete(rk);
          graphicsDrawStates.delete(rk);
          th?.forgetField?.(rk);
          as2Th?.forgetField?.(rk);
        }
      }else{
        th?.pruneDeadFields?.();
        as2Th?.pruneDeadFields?.();
      }
      const focusTarget=sh?.stage?.focus;
      if(focusTarget&&focusTarget!==sh?.stage&&!alive(focusTarget)){
        try{sh.changeFocus(null);}catch(_){}
      }
    }
    function createDynamic(allocation) {
      const ref=JSON.parse(player.create_display(allocation));
      snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
      const owner=allocation==='text_field'?'text':allocation;
      if(ref?.generation!==undefined)ownerCache.set(placementKey(refKey(ref),ref.generation),{owner,staticText:false});
      const proxy=proxyForRef(ref);
      const r=referenceOf(proxy);
      if(r)ownerCache.set(placementKey(r.key,r.lifetime),{owner,staticText:false});
      return proxy;
    }
    function placeAtDepth(parent,child,depth,deliver=true) {
      requireContainer(parent);ownerInfo(child);
      nodes();
      const packet=JSON.parse(player.as2_place_depth(referenceOf(parent).key,referenceOf(child).key,legacyDepth(depth)));
      snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
      pruneDeadHostFields();
      if(deliver)onMutation(packet.events);return packet.events;
    }
    function initValues(value) {
      const result=[];
      if(value!==null&&typeof value==='object')for(const [key,item]of Object.entries(Object.getOwnPropertyDescriptors(value))){
        if(!item.enumerable)continue;
        if(!Object.hasOwn(item,'value'))throw new TypeError('AS2 initObject requires ordinary enumerable data properties; accessors are unsupported.');
        if(result.length>=1024)throw new RangeError('AS2 initObject exceeds 1024 properties.');
        result.push([key,item.value]);
      }
      return result;
    }
    function initializeLegacy(clip,values) {
      for(const [key,value]of values){
        if(callbackNames.has(key))setLegacyCallback(clip,key,value);
        else {const ordinary=referenceOf(clip)?.as2TimelineRef?.(key);if(ordinary)ordinary.set(value);else clip[key]=value;}
      }
    }
    function targetPath(target) {
      ownerInfo(target);
      const path=player.as2_target_path(referenceOf(target).key,false);
      if(!levelId)return path;
      const list=nodes();
      let top=descriptor(target,list);
      while(top.parent_ref)top=parentNode(top,list);
      const level=levelId(nodeProxy(top));
      return level?path.replace(/^_level0/,'_level'+level):path;
    }
    function resolveTarget(value,relative=proxyFor([]),legacyCase=false) {
      if(typeof value!=='string'){ownerInfo(value);return value;}
      ownerInfo(relative);
      const level=getLevel&&/^_level([0-9]+)(?:[./](.*))?$/i.exec(value);
      if(level){
        relative=getLevel(Number(level[1]));
        if(!relative||!level[2])return relative;
        value=level[2];
      }
      const ref=JSON.parse(
        legacyCase&&typeof player.as2_resolve_target_case==='function'
          ? player.as2_resolve_target_case(referenceOf(relative).key,value,true)
          : player.as2_resolve_target(referenceOf(relative).key,value)
      );
      return ref?proxyForRef(ref):undefined;
    }
    function legacyDrawing(target) {
      const drawing=graphics(target);
      return {
        setMask:(...args)=>{
          descriptor(target);
          if(!args.length)return undefined;
          const raw=args[0];
          if(raw===null||raw===undefined){set(target,'mask',null);return true;}
          let mask=raw;
          if(typeof raw==='string'){
            if(!raw)return false;
            const isLegacy=Boolean(isLegacyCase?.());
            const caller=getLegacyCaller?.();
            const parent=parentSpace(target);
            if(/^(?:_root|_level\d+|\/|_parent|\.\.|this)(?:$|[./])/i.test(raw)){
              mask=resolveTarget(raw,target,isLegacy);
            }else{
              const bases=[];
              if(caller&&alive(caller))bases.push(caller);
              if(parent&&parent!==getStage()&&!bases.includes(parent))bases.push(parent);
              if(!bases.includes(target))bases.push(target);
              const root=proxyFor([]);
              if(root&&!bases.includes(root))bases.push(root);
              mask=undefined;
              for(const base of bases){
                const resolved=resolveTarget(raw,base,isLegacy);
                if(resolved){mask=resolved;break;}
              }
            }
          }
          // Pinned Ruffle AVM1 set_mask returns Boolean success, despite the
          // Adobe reference's Void annotation. Missing arguments are a no-op.
          if(!mask||!referenceOf(mask))return false;
          set(target,'mask',mask);return true;
        },
        beginFill:(color,alpha=100)=>{
          if(color===undefined||color===null){drawing.endFill();return;}
          const c=typeof color==='number'&&Number.isFinite(color)?((color>>>0)&0xffffff):color;
          const a=typeof alpha==='number'&&Number.isFinite(alpha)?Math.max(0,Math.min(100,alpha))/100:alpha/100;
          drawing.beginFill(c,a);
        },
        beginBitmapFill:(bitmap,matrix=null,repeat=true,smoothing=false)=>drawing.beginBitmapFill(bitmap,matrix??null,Boolean(repeat),Boolean(smoothing)),
        beginGradientFill:(type,colors,alphas,ratios,matrix,spread='pad',interpolation='RGB',focal=0)=>as2GradientHelpers.get(drawing)('begin_gradient_fill',type,colors,alphas,ratios,matrix,spread,interpolation,focal),
        lineGradientStyle:(type,colors,alphas,ratios,matrix,spread='pad',interpolation='RGB',focal=0)=>as2GradientHelpers.get(drawing)('line_gradient_style',type,colors,alphas,ratios,matrix,spread,interpolation,focal),
        endFill:drawing.endFill,lineStyle:(width,color=0,alpha=100,...options)=>{
          const c=typeof color==='number'&&Number.isFinite(color)?((color>>>0)&0xffffff):color;
          const a=typeof alpha==='number'&&Number.isFinite(alpha)?Math.max(0,Math.min(100,alpha))/100:alpha/100;
          drawing.lineStyle(width,c,a,...options);
        },
        moveTo:drawing.moveTo,lineTo:drawing.lineTo,curveTo:drawing.curveTo,clear:drawing.clear,
        getTextSnapshot:()=>{const host=getAS2Text();if(!host)throw new Error('AS2 text snapshot service is missing; re-export the project.');descriptor(target);return host.snapshotFor(referenceOf(target).key);},
        getNextHighestDepth:()=>{requireContainer(target);return player.as2_next_depth(referenceOf(target).key);},
        getInstanceAtDepth:depth=>{
          requireContainer(target);if(!Number.isInteger(depth)||depth< -16384||depth>1048575)throw new RangeError('AS2 lookup depth requires an integer from -16384 through 1048575.');
          const ref=JSON.parse(player.as2_child_at_depth(referenceOf(target).key,depth));return ref?proxyForRef(ref):undefined;
        },
        swapDepths:value=>{
          let depth=value;
          if(typeof value!=='number'){
            const other=resolveTarget(value,parentSpace(target));
            if(!other)throw new ReferenceError('swapDepths target path was not found.');
            if(parentSpace(other)!==parentSpace(target))throw new TypeError('swapDepths requires siblings in the same container.');
            depth=player.as2_get_depth(referenceOf(other).key);
          }
          flushGraphics();
          player.as2_swap_depth(referenceOf(target).key,swapDepth(depth));
          snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
        },
        duplicateMovieClip:(name,depth,initObject)=>{
          descriptor(target);if(typeof name!=='string')throw new TypeError('duplicateMovieClip requires a string instance name.');
          nodes();
          const values=initValues(initObject),packet=JSON.parse(player.as2_duplicate(referenceOf(target).key,name,legacyDepth(depth)));
          snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
          pruneDeadHostFields();
          const clip=proxyForRef(packet.object_ref);initializeLegacy(clip,values);onMutation(packet.events);return clip;
        },
        attachBitmap:(data,depth,pixelSnapping='auto',smoothing=false)=>{
          legacyDepth(depth);
          const image=new builtins['flash.display.Bitmap'](data,pixelSnapping,smoothing);placeAtDepth(target,image,depth);
        },
        createTextField:(name,depth,x,y,width,height)=>{
          if(typeof name!=='string'||new TextEncoder().encode(name).length>4096)throw new TypeError('createTextField requires a name of at most 4096 UTF-8 bytes.');
          legacyDepth(depth);
          if(![x,y,width,height].every(Number.isFinite)||width<0||height<0)throw new RangeError('createTextField requires finite coordinates and nonnegative box dimensions.');
          const text=new builtins['flash.text.TextField']();text.name=name;text.x=x;text.y=y;text.width=width;text.height=height;
          placeAtDepth(target,text,depth);return text;
        },
        createEmptyMovieClip:(name,depth)=>{
          if(name===undefined||name===null)name=String(name);
          if(typeof name!=='string'||new TextEncoder().encode(name).length>4096)throw new TypeError('createEmptyMovieClip requires a name of at most 4096 UTF-8 bytes.');
          legacyDepth(depth);
          const clip=createDynamic('movie_clip');clip.name=name;
          placeAtDepth(target,clip,depth);return clip;
        },
        removeMovieClip:()=>{
          descriptor(target);
          const parent=parentSpace(target);
          if(!parent||parent===getStage())return;
          const key=referenceOf(target).key;
          const depth=player.as2_get_depth(key);
          if(depth<0||depth>1048575)return;
          nodes();
          const sh=getStageHost?.();
          if(sh?.stage?.focus===target){try{sh.changeFocus(null);}catch(_){}}
          const packet=JSON.parse(player.as2_depth_manager(key,JSON.stringify({op:'remove'})));
          const normRef=r=>r&&typeof r==='object'?{id:String(r.id),generation:String(r.generation)}:r;
          const retired=(packet.retired||[]).map(normRef);
          const events=(packet.events||[]).map(ev=>({...ev,target_ref:normRef(ev.target_ref),route:Array.isArray(ev.route)?ev.route.map(normRef):[]}));
          pendingGraphicsOps.delete(key);
          graphicsDrawStates.delete(key);
          getText?.()?.forgetField?.(key);
          getAS2Text?.()?.forgetField?.(key);
          pruneDeadHostFields(retired);
          snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
          if(events.length)onMutation(events);
        },
        attachMovie:(identifier,name,depth,initObject)=>{
          requireContainer(target);
          if(typeof identifier!=='string'||!identifier)throw new TypeError('attachMovie requires the exact Export identifier of a MovieClip symbol.');
          if(typeof name!=='string'||new TextEncoder().encode(name).length>4096)throw new TypeError('attachMovie requires a name of at most 4096 UTF-8 bytes.');
          legacyDepth(depth);
          const values=initValues(initObject);
          const linkedRef=JSON.parse(player.create_linked(identifier));
          snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
          const clip=proxyForRef(linkedRef);clip.name=name;
          initializeLegacy(clip,values);
          const events=placeAtDepth(target,clip,depth,false);
          prepareLinked(clip,false,identifier);onMutation(events);return clip;
        },
      };
    }
    // Input targets use the authoritative graph and raw geometry, independently
    // of rendered ColorTransform alpha. Filters never add hit geometry.
    const inputNames={mouseEnabled:'mouse_enabled',mouseChildren:'mouse_children',buttonMode:'button_mode',useHandCursor:'use_hand_cursor',hitArea:'hit_area',doubleClickEnabled:'double_click_enabled',tabEnabled:'tab_enabled',tabIndex:'tab_index',tabChildren:'tab_children',focusRect:'focus_rect'};
    const dragOwners=new Set(['sprite','movie_clip','graphic']);
    const existingCallbackNames=new Set(['onEnterFrame','onPress','onRelease','onReleaseOutside','onRollOver','onRollOut']);
    const buttonCallbacks=new Set(['onPress','onRelease','onReleaseOutside','onRollOver','onRollOut','onDragOver','onDragOut']);
    const callbackNames=new Set([...existingCallbackNames,'onMouseDown','onMouseMove','onMouseUp','onKeyDown','onKeyUp','onSetFocus','onKillFocus','onDragOver','onDragOut','onUnload']);
    const as2InputNames={enabled:'enabled',focusEnabled:'focus_enabled',tabEnabled:'tab_enabled',tabIndex:'tab_index',tabChildren:'tab_children',trackAsMenu:'track_as_menu',_focusrect:'focus_rect',forceSmoothing:'force_smoothing',_lockroot:'lock_root'};
    let as2TabActive=false,pressedInside=false;
    function as2Settings(request={op:'get'}){
      if(request.op==='get'&&as2SettingsCache)return as2SettingsCache;
      const res=JSON.parse(player.as2_settings_command(JSON.stringify(request)));
      as2SettingsCache=res;
      return res;
    }
    function as2GlobalPropRef(name,check=null){
      if(!['_quality','_highquality','_focusrect','_soundbuftime'].includes(name))return null;
      return {
        has:()=>true,
        delete:()=>false,
        get:()=>{
          check?.();
          const current=as2Settings();
          return name==='_quality'?current.quality:name==='_highquality'?current.high_quality:name==='_soundbuftime'?current.sound_buf_time:current.focus_rect;
        },
        set:value=>{
          check?.();
          if(name==='_quality')as2Settings({op:'set_quality',value:String(value)});
          else if(name==='_highquality')as2Settings({op:'set_high_quality',value:Number(value)});
          else if(name==='_soundbuftime')as2Settings({op:'set_sound_buf_time',value:Number(value)});
          else as2Settings({op:'set_focus_rect',value:Boolean(value)});
          return value;
        },
      };
    }
    function toggleHighQuality(){return as2Settings({op:'toggle_high_quality'}).high_quality;}
    function showRedrawRegions(enable,color){
      const request={op:'show_redraw_regions',enable:Boolean(enable)};
      if(color!==undefined){
        const numeric=Number(color);
        if(!Number.isInteger(numeric)||numeric<0||numeric>0xffffff)throw new RangeError('showRedrawRegions color requires a 24-bit RGB integer.');
        request.color=numeric;
      }
      const next=as2Settings(request);
      onRedrawRegionsChange?.(next);
    }
    function as2RedrawRegions(){
      if(typeof player.as2_settings_command!=='function')return {enabled:false,color:0xff0000};
      const cur=as2Settings();
      return {enabled:Boolean(cur.redraw_regions),color:Number.isInteger(cur.redraw_region_color)?cur.redraw_region_color:0xff0000};
    }
    function as2Input(target,request={op:'get'}){ownerInfo(target);return JSON.parse(player.as2_input_command(referenceOf(target).key,JSON.stringify(request)));}
    function buttonLike(target){const ref=referenceOf(target),record=ref&&legacy.get(ref.key+'\u0000'+ref.lifetime);return [...buttonCallbacks].some(name=>hasCallback(record,name))||Boolean(record?.authoredButton?.some(entry=>entry.event==='keyPress'));}
    function as2CanFocus(target){if(target===null||target===undefined)return true;if(!alive(target))return false;const ok=as2Input(target,{op:'focusable',has_button_handler:buttonLike(target)});if(ok)as2TabActive=true;return ok;}
    function as2Ref(target,name){
      const ordinary=referenceOf(target)?.as2TimelineRef?.(name);if(ordinary)return ordinary;
      if(name==='_accProps'&&['movie_clip','button','text'].includes(ownerOf(target)))return {has:()=>accProps.has(target),delete:()=>accProps.delete(target),get:()=>accProps.get(target),set:value=>{if(value===undefined)accProps.delete(target);else accProps.set(target,value);return value;}};
      if((name==='width'||name==='height')&&ownerOf(target)==='video')return {has:()=>true,delete:()=>false,get:()=>getVideo().get(target,name==='width'?'videoWidth':'videoHeight'),set:()=>{throw new TypeError('AS2 Video.width/height report decoded dimensions; use _width/_height to resize.');}};
      if(name==='getSWFVersion'&&ownerOf(target)==='movie_clip')return {has:()=>true,delete:()=>false,get:()=>()=>{descriptor(target);return 8;},set:()=>{throw new TypeError('MovieClip.getSWFVersion is read-only.');}};
      if(['_quality','_highquality','_soundbuftime'].includes(name)&&['movie_clip','button','text'].includes(ownerOf(target)))return as2GlobalPropRef(name,()=>descriptor(target));
      if(['loadMovie','unloadMovie','getBytesLoaded','getBytesTotal'].includes(name)&&ownerOf(target)==='movie_clip'){
        const method=()=>{const loader=getLoader();if(!loader)throw new Error('MovieClip image methods require the publication Loader service.');return loader.as2MovieMethods(target)[name];};
        return {has:()=>true,delete:()=>false,get:method,set:()=>{throw new TypeError('MovieClip image methods are read-only.');}};
      }
      if(['blendMode','cacheAsBitmap','opaqueBackground','scale9Grid'].includes(name)){
        const owner=ownerOf(target);if(!['movie_clip','button','text'].includes(owner)||(name==='opaqueBackground'&&owner!=='movie_clip')||(name==='scale9Grid'&&owner==='text'))return null;
        const call=request=>JSON.parse(player.as2_render_command(referenceOf(target).key,JSON.stringify(request)));
        if(name==='scale9Grid'){
          return {
            has:()=>true,
            delete:()=>{call({op:'set',name,value:null});return true;},
            get:()=>{const grid=call({op:'get'}).scale9Grid;return grid?new Rectangle(grid[0],grid[1],grid[2],grid[3]):undefined;},
            set:value=>{
              if(value!==null&&value!==undefined&&!Rectangle.__nfIs(value))throw new TypeError('scale9Grid requires a flash.geom.Rectangle, null or undefined.');
              call({op:'set',name,value:value==null?null:{x:value.x,y:value.y,width:value.width,height:value.height}});
              return value;
            },
          };
        }
        return {has:()=>true,delete:()=>false,get:()=>call({op:'get'})[name],set:value=>{const next=call({op:'prepare',name,value});if(next.isolated)beforeRaster(target);call({op:'set',name,value});return value;}};
      }
      if(!Object.hasOwn(as2InputNames,name)&&!callbackNames.has(name))return null;
      const owner=ownerOf(target);if(!['movie_clip','button','text'].includes(owner))return null;
      if((name==='forceSmoothing'||name==='_lockroot')&&owner!=='movie_clip')return null;
      if(callbackNames.has(name)){
        if(owner==='text')return null;
        return {has:()=>true,delete:()=>{setLegacyCallback(target,name,null);return true;},get:()=>target[name],set:value=>{setLegacyCallback(target,name,value);return value;}};
      }
      if((owner==='text'&&['enabled','focusEnabled','tabChildren','trackAsMenu','_focusrect'].includes(name))||(name==='focusEnabled'&&owner!=='movie_clip'))return null;
      return {has:()=>true,delete:()=>{as2Input(target,{op:'set',name,value:null});return true;},get:()=>{const value=as2Input(target)[as2InputNames[name]];return value===null?undefined:value;},set:value=>{const payload=name==='_lockroot'?Boolean(value):(value===undefined?null:value);as2Input(target,{op:'set',name,value:payload});if(name==='enabled'&&owner==='button'&&!as2Input(target).enabled){if(buttonOver===target){buttonState(target,0);buttonOver=null;}if(buttonPressed===target){buttonState(target,0);buttonPressed=null;}buttonState(target,0);}if(name!=='_lockroot')as2TabActive=true;return value;}};
    }
    function as2Tab(event={}){
      if(!as2TabActive||event.defaultPrevented)return false;
      const button_targets=[];for(const record of legacy.values())if(alive(record.target)&&buttonLike(record.target))button_targets.push(record.ref.objectRef);
      const refs=as2Input(proxyFor([]),{op:'tab_order',button_targets});if(!refs.length)return false;
      const stage=getStage(),current=stage.focus,position=current?refs.findIndex(ref=>refKey(ref)===referenceOf(current)?.key):-1;
      const next=position<0?(event.shiftKey?refs.length-1:0):(position+(event.shiftKey?-1:1)+refs.length)%refs.length;
      event.preventDefault?.();
      const nextProxy=proxyForRef(refs[next]),host=getStageHost();
      if(host?.changeFocus)host.changeFocus(nextProxy,'key',event);else stage.focus=nextProxy;
      return true;
    }

    let dragging=null,pressed=null,hovered=null;
    const drops=new WeakMap();
    let hasCustomAccessibility = false;
    let contextMenus=new WeakMap(),accessImpls=new WeakMap(),buttonRecords=new WeakMap(),softKeyboardNeeds=new WeakMap(),softKeyboardRects=new WeakMap();
    function buttonRecord(target){let rec=buttonRecords.get(target);if(!rec){rec={upState:null,overState:null,downState:null,hitTestState:null,volume:1,pan:0};buttonRecords.set(target,rec);}return rec;}
    function ownsInputProperty(owner,name){
      if(name==='mouseChildren'||name==='tabChildren')return containerOwners.includes(owner);
      if(name==='buttonMode'||name==='hitArea')return spriteOwners.includes(owner);
      if(name==='useHandCursor')return spriteOwners.includes(owner)||owner==='button';
      return interactiveOwners.includes(owner);
    }
    function inputOf(node){
      const defaults={mouse_enabled:true,mouse_children:true,button_mode:node.owner==='button',movieclip_enabled:true,use_hand_cursor:true,hit_area:null,double_click_enabled:false,tab_enabled:false,tab_index:-1,tab_children:true,focus_rect:null,button_enabled:true,track_as_menu:false};
      if(Object.hasOwn(node,'input'))return node.input?{...defaults,...node.input}:null;
      return interactiveOwners.includes(node.owner)?defaults:null;
    }
    function nativeInput(target){const node=descriptor(target);if(!inputOf(node))throw new TypeError('This display object is not interactive.');return inputOf(node);}
    function inputWrite(target,name,value){
      const node=descriptor(target);
      if(name!=='enabled'&&name!=='button_enabled'&&name!=='track_as_menu'&&!ownsInputProperty(node.owner,name))throw new TypeError(`${name} is not supported on this display object.`);
      const input=nativeInput(target);
      const key=name==='enabled'?'movieclip_enabled':name==='button_enabled'?'button_enabled':name==='track_as_menu'?'track_as_menu':inputNames[name];
      let normalized=value;
      if(name==='hitArea'){if(value!==null)descriptor(value);normalized=value===null?null:referenceOf(value).objectRef;}
      else if(name==='tabIndex'){if(typeof value!=='number'||!Number.isFinite(value))throw new TypeError('tabIndex requires a finite integer.');normalized=value|0;}
      else if(name==='focusRect'){if(value!==null&&typeof value!=='boolean')throw new TypeError('focusRect requires Boolean or null.');normalized=value;}
      else if(typeof value!=='boolean')throw new TypeError(`${name} requires a Boolean.`);
      const previous=input[key];
      const next={...input,[key]:normalized};
      if(name==='tabEnabled')next.tab_enabled_override=normalized;
      try{player.object_input_update(referenceOf(target).key,JSON.stringify(next));}catch(error){if(error instanceof Error)throw error;throw new Error(String(error),{cause:error});}
      if(previous!==normalized){
        if(name==='tabEnabled')onTabChange(target,'tabEnabledChange');
        else if(name==='tabIndex')onTabChange(target,'tabIndexChange');
        else if(name==='tabChildren')onTabChange(target,'tabChildrenChange');
      }
    }
    function nodeShapes(node){if(node.text)return[{type:'text_field',field:node.text}];if(node.video)return[{type:'video_frame',...node.video}];if(node.bitmap&&!node.bitmap.disposed)return[{type:'bitmap_pixels',...node.bitmap,smoothing:node.smoothing,pixel_snapping:'never'}];if(node.fte_draws?.length)return node.fte_draws.map(r=>({type:'fte_run',...r}));if(node.owner==='text_line'){const tb=getFte3D()?.textLineBounds?.(nodeProxy(node));if(tb)return[{type:'fte_run',x:tb.x,y:tb.y,width:tb.width,font_size:tb.height/1.2}];}return node.kind?[node.kind]:[];}
    function leafStrokeHalf(kind,world){
      const hasPaint=Boolean((kind.stroke&&kind.stroke[3]>0)||kind.stroke_gradient||kind.stroke_bitmap);
      if(!hasPaint)return 0;
      const wsx=Math.hypot(world[0],world[1])||1,wsy=Math.hypot(world[2],world[3])||1,avg=Math.max(1e-6,(wsx+wsy)*0.5);
      if(kind.stroke_hairline)return 0.5/avg;
      const w=kind.stroke_width||0;if(w<=0)return 0;
      const mode=kind.stroke_scale_mode||'normal';
      return mode==='none'?(w*0.5)/avg:mode==='horizontal'?(w*0.5*wsx)/avg:mode==='vertical'?(w*0.5*wsy)/avg:w*0.5;
    }
    function legacyHitOwner(node,list){
      for(let current=node;current;current=parentNode(current,list)){
        if(current.owner!=='movie_clip'&&current.owner!=='button')continue;
        const target=nodeProxy(current);
        if(buttonLike(target))return inputOf(current)?.mouse_enabled&&as2Input(target).enabled;
      }
      return false;
    }
    function leafHit(node,x,y,hitGeometry=false){
      let q;try{q=point(inverse(node.world),x,y);}catch(_){return false;}
      for(const source of [...nodeShapes(node),...(node.graphics||[])]){
        // A transparent solid can be the entire interactive surface of a legacy
        // clip. Keep stroke-only paths hollow and never alter the painted shape.
        const kind=source.fill?.[3]===0&&!source.fill_gradient&&!source.fill_bitmap
          &&!source.stroke?.[3]&&!source.stroke_gradient&&!source.stroke_bitmap
          &&(source.type==='rectangle'||source.type==='ellipse'||source.commands?.some(op=>op.op==='close'))
          &&(hitGeometry===true||(hitGeometry&&legacyHitOwner(node,hitGeometry)))
          ?{...source,fill:[0,0,0,255]}:source;
        if(kind.type==='rectangle'){const stroke=leafStrokeHalf(kind,node.world);const hasFill=Boolean((kind.fill&&kind.fill[3]>0)||kind.fill_gradient||kind.fill_bitmap);const inside=q.x>=0&&q.y>=0&&q.x<=kind.width&&q.y<=kind.height,outer=q.x>=-stroke&&q.y>=-stroke&&q.x<=kind.width+stroke&&q.y<=kind.height+stroke,inner=q.x>stroke&&q.y>stroke&&q.x<kind.width-stroke&&q.y<kind.height-stroke;if((hasFill&&inside)||(stroke&&outer&&!inner))return true;}
        else if(kind.type==='fte_run'){const w=kind.width||kind.text.length*kind.font_size*0.6,h=kind.font_size*1.2;if(q.x>=kind.x&&q.x<=kind.x+w&&q.y>=kind.y&&q.y<=kind.y+h)return true;}
        else if(kind.type==='ellipse'){const stroke=leafStrokeHalf(kind,node.world);const hasFill=Boolean((kind.fill&&kind.fill[3]>0)||kind.fill_gradient||kind.fill_bitmap);if(kind.width>0&&kind.height>0){const ellipse=(rx,ry)=>rx>0&&ry>0&&Math.pow((q.x-kind.width/2)/rx,2)+Math.pow((q.y-kind.height/2)/ry,2)<=1;if((hasFill&&ellipse(kind.width/2,kind.height/2))||(stroke&&ellipse(kind.width/2+stroke,kind.height/2+stroke)&&!ellipse(kind.width/2-stroke,kind.height/2-stroke)))return true;}}
        else if(kind.type==='text_field'){const b=kind.field.box?{left:0,top:0,right:kind.field.box.width,bottom:kind.field.box.height}:getText().bounds({...kind.field,alpha:255},true);if(b&&q.x>=b.left&&q.y>=b.top&&q.x<=b.right&&q.y<=b.bottom)return true;}
        else if(kind.type==='text'){const lines=kind.text.split('\n');if(q.x>=0&&q.y>=0&&q.y<=lines.length*kind.font_size*1.2&&q.x<=Math.max(0,...lines.map(line=>measureText(line,kind))))return true;}
        else if(kind.type==='bitmap_pixels'){if(getBitmap()?.cache.hit(kind,q.x,q.y))return true;}
        else if(kind.type==='video_frame'){if(getVideo()?.get(nodeProxy(node),'videoWidth')>0&&q.x>=0&&q.y>=0&&q.x<kind.width&&q.y<kind.height)return true;}
        else if(kind.type==='path'||kind.type==='gradient_path'||kind.type==='painted_path'){if(!shapeContains)throw new Error('Shape hit testing requires the Canvas Path2D service.');if(shapeContains(kind,q.x,q.y,node.world))return true;}
      }
      return false;
    }
    function buttonHit(node,x,y) {
      return (node.button_hits||[]).some(item=>leafHit({...node,world:multiply(node.world,item.transform),kind:item.kind,graphics:[],text:null,video:null,bitmap:null},x,y,true));
    }
    function shapeHit(target,x,y,snap=snapshot(),respectVisibility=false,hitGeometry=false){
      const list=snap.objects,source=descriptor(target,list);
      if(source.owner==='button'&&(source.button_hit_authoritative||source.button_hits?.length)){
        return (!respectVisibility||source.effective_visible)&&(!source.clip_ids?.length||clipsContain?.(snap,source.clip_ids,x,y))&&buttonHit(source,x,y);
      }
      for(const node of list)if(descendant(node,source,list)&&(!respectVisibility||node.effective_visible)&&(!node.clip_ids?.length||clipsContain?.(snap,node.clip_ids,x,y))&&leafHit(node,x,y,hitGeometry))return true;
      return false;
    }
    function resolveInput(target,list=nodes(),x=null,y=null){
      if(!target||target===getStage())return null;
      let chosen=null;
      for(let node=descriptor(target,list);node;node=parentNode(node,list)){
        if(node.on_stage===false||node.effective_visible===false)return null;
        const input=inputOf(node);if(!input)continue;
        if(node.owner==='button'&&(node.button_hit_authoritative||node.button_hits?.length)&&x!==null&&!buttonHit(node,x,y))return null;
        if(node.owner==='button'&&input.mouse_enabled)chosen=node;
        if(!chosen&&input.mouse_enabled)chosen=node;
        if(input.mouse_children===false&&nodeKey(node)!==referenceOf(target).key){if(!input.mouse_enabled)return null;chosen=node;}
      }
      if(!chosen)return null;
      if(inputOf(chosen).hit_area&&x!==null&&!shapeHit(proxyForRef(inputOf(chosen).hit_area),x,y,snapshot(),false,true))return null;
      return nodeProxy(chosen);
    }
    function inputRoute(owner,list=nodes(),x=null,y=null){
      const target=resolveInput(owner,list,x,y);if(!target)return null;
      let nearest=descriptor(owner,list);while(nearest&&!inputOf(nearest))nearest=parentNode(nearest,list);
      // Authored Click scripts on a noninteractive leaf keep their own source
      // identity; retargeting an interactive branch must not bypass its flags.
      const authored=nearest&&nodeKey(nearest)===referenceOf(target).key?owner:target;
      return {owner:authored,target};
    }
    const pointerEvents=[
      'click','doubleClick','mouseDown','mouseUp','mouseMove','mouseOver','mouseOut','mouseWheel',
      'rollOver','rollOut','releaseOutside','contextMenu','rightClick','rightMouseDown','rightMouseUp',
      'middleClick','middleMouseDown','middleMouseUp','touchBegin','touchEnd','touchMove','touchTap',
      'touchOver','touchOut','touchRollOver','touchRollOut','mouseFocusChange','link',
    ];
    function passiveLabel(node,route,list){
      const field=node.text;
      if(node.owner!=='text'||field?.field_type!=='dynamic'||route.target!==nodeProxy(node))return false;
      if(field.format?.url||field.default_format?.url||field.format_runs?.some(run=>run.format?.url)
        ||(field.html&&/<a\s/i.test(field.text||'')))return false;
      if(field.as2_viewport?.active||field.selection_begin!==field.selection_end
        ||field.always_show_selection||getStage()?.focus===route.target)return false;
      if(field.selectable===false||isFilteredEditingTarget(route.target))return true;
      // Legacy captions can inherit TextField's default selectable flag. Cover
      // static caption symbols and formatted labels directly over a sibling
      // Hit button. Never override named, bound or runtime-edited text.
      const parent=parentNode(node,list);
      const options=node.kind?.format?.fieldOptions||node.kind?.format?.field_options;
      return !node.name&&node.kind?.type==='text_box'&&node.authored_path?.length
        &&(parent?.owner==='graphic'||parent?.owner==='movie_clip')
        &&((!parent.name&&!parent.class_name&&parent.total_frames===1&&parent.children?.length===1)
          ||(options?.format_runs?.length>1&&parent.children?.some(child=>{
            const item=list.__byKey.get(refKey(child));
            return item?.owner==='button'&&item.button_hit_authoritative;
          })))
        &&!options?.variable&&options?.selectable===undefined
        &&field.revision==='1'&&field.text===node.kind.text&&!field.multiline;
    }
    function acceptsOverlayHit(overlays,button,route,list,painted){
      // AVM1 menus can paint captions and animated art above a Hit-only button.
      // Restrict retargeting to the same container and an actual on(...) handler.
      if(button.owner!=='button'||!button.button_hit_authoritative||!button.button_hits?.length
        ||button.children?.length||painted.has(nodeKey(button))||button.input?.hit_area
        ||button.input?.button_enabled===false||route.target!==nodeProxy(button))return false;
      const ref=referenceOf(route.target),record=legacy.get(ref.key+'\0'+ref.lifetime);
      if(!record?.authoredButton.some(entry=>entry.event!=='keyPress'))return false;
      const container=parentNode(button,list);
      if(!container)return false;
      for(const overlay of overlays){
        if(!descendant(overlay,container,list)||refKey(overlay.namespace_ref)!==refKey(button.namespace_ref))return false;
        for(let node=overlay;node!==container;node=parentNode(node,list)){
          const target=nodeProxy(node),input=node.input;
          if(input?.button_mode||input?.hit_area||input?.tab_enabled||input?.double_click_enabled
            ||buttonLike(target)||hasPointerObserver(target,pointerEvents))return false;
        }
      }
      return typeof player.as2_input_command!=='function'||as2Input(route.target).enabled;
    }
    function pickDetails(x,y,exclude=null){
      if(!Number.isFinite(x)||!Number.isFinite(y))return null;
      const snap=snapshot(),list=snap.objects,painted=new Set(snap.draws.map(item=>refKey(item.owner_ref))),excluded=exclude&&alive(exclude)?descriptor(exclude,list):null;
      // Runtime objects are emitted in display preorder; reversing it tests the
      // foremost child before its container and earlier siblings.
      const overlays=[];let foreground=null;
      for(let i=list.length-1;i>=0;i--){const node=list[i];if(node.on_stage===false||node.effective_visible===false||(excluded&&descendant(node,excluded,list)))continue;
        if(node.clip_ids?.length&&!clipsContain?.(snap,node.clip_ids,x,y))continue;
        const area=node.input?.hit_area;
        const hit=area?shapeHit(proxyForRef(area),x,y,snap,false,true):node.owner==='button'&&(node.button_hit_authoritative||node.button_hits?.length)?buttonHit(node,x,y):painted.has(nodeKey(node))&&leafHit(node,x,y,legacy.size?list:false);
        if(!hit)continue;
        const result=inputRoute(nodeProxy(node),list,x,y);
        if(!result)continue;
        if(exclude||!legacy.size)return result;
        if(node.owner==='button'&&foreground){
          return acceptsOverlayHit(overlays,node,result,list,painted)?result:foreground;
        }
        const art=node.owner==='shape'&&node.authored_path?.length&&!node.input&&!node.graphics?.length;
        if(!art&&!passiveLabel(node,result,list))return foreground||result;
        foreground??=result;
        overlays.push(node);
      }
      return foreground;
    }
    function pick(x,y,exclude=null){return pickDetails(x,y,exclude)?.target||null;}
    function hitTestPoint(target,x,y,shape=false){if(!Number.isFinite(x)||!Number.isFinite(y)||typeof shape!=='boolean')throw new TypeError('hitTestPoint requires finite Stage coordinates and a Boolean shapeFlag.');if(shape)return shapeHit(target,x,y);const b=bounds(target,null,true);return b.width>0&&b.height>0&&x>=b.x&&y>=b.y&&x<=b.x+b.width&&y<=b.y+b.height;}
    function hitTestObject(target,other){descriptor(other);const a=bounds(target,null,true),b=bounds(other,null,true);return a.width>0&&a.height>0&&b.width>0&&b.height>0&&a.x<b.x+b.width&&b.x<a.x+a.width&&a.y<b.y+b.height&&b.y<a.y+a.height;}
    function mousePoint(target){const stage=getStage();return convert(target,{x:stage?.mouseX||0,y:stage?.mouseY||0},false);}
    function dragPoint(target){const parent=parentSpace(target),stage=getStage();return !parent||parent===stage?{x:stage?.mouseX||0,y:stage?.mouseY||0}:convert(parent,{x:stage?.mouseX||0,y:stage?.mouseY||0},false);}
    function startDrag(target,lockCenter=false,rect=null){const node=descriptor(target);if(!dragOwners.has(node.owner))throw new TypeError('startDrag requires Sprite or MovieClip.');if(!node.on_stage)throw new Error('startDrag requires an attached display object.');if(typeof lockCenter!=='boolean')throw new TypeError('startDrag lockCenter requires a Boolean.');let box=null;if(rect!==null){if(!Rectangle.__nfIs(rect))throw new TypeError('startDrag bounds require Rectangle or null.');const values=[rect.x,rect.y,rect.width,rect.height];if(!values.every(Number.isFinite)||values.some(v=>Math.abs(v)>1e12)||rect.width<0||rect.height<0)throw new RangeError('Drag bounds require finite coordinates within ±1e12 and nonnegative size.');box={x:rect.x,y:rect.y,width:rect.width,height:rect.height};}const p=dragPoint(target);dragging={target,parent:refKey(node.parent_ref),offsetX:lockCenter?0:node.local_matrix[4]-p.x,offsetY:lockCenter?0:node.local_matrix[5]-p.y,box};updateDrag();}
    function updateDrag(){if(!dragging)return;const d=dragging;if(!alive(d.target)){dragging=null;return;}const node=descriptor(d.target);if(node.on_stage===false||node.effective_visible===false||refKey(node.parent_ref)!==d.parent){dragging=null;return;}const p=dragPoint(d.target);let x=p.x+d.offsetX,y=p.y+d.offsetY;if(d.box){x=Math.max(d.box.x,Math.min(d.box.x+d.box.width,x));y=Math.max(d.box.y,Math.min(d.box.y+d.box.height,y));}if(!Number.isFinite(x)||!Number.isFinite(y)||Math.abs(x)>1e12||Math.abs(y)>1e12)throw new RangeError('Drag coordinates exceed the finite display range.');if(!invoke(d.target,'set_property','x',x)||!invoke(d.target,'set_property','y',y))throw new Error('The runtime rejected movement of this drag target.');drops.set(d.target,pick(getStage().mouseX,getStage().mouseY,d.target));}
    function stopDrag(target){if(dragging){updateDrag();dragging=null;}}
    function legacyPath(target){if(!target||!alive(target))return '';const names=[];for(let current=target;current&&current!==getStage();current=parentSpace(current)){const node=descriptor(current);if(!node.parent_ref)break;if(!node.name||/[/.]/.test(node.name))throw new TypeError('AS2 _droptarget paths require named placements without slash or dot; use dropTarget for stable object identity.');names.push(node.name);}return '/'+names.reverse().join('/');}
    function callbackOwner(target,names){while(target&&target!==getStage()&&alive(target)){const ref=referenceOf(target),record=legacy.get(ref.key+'\u0000'+ref.lifetime);if(as2Input(target).enabled&&names.some(name=>hasCallback(record,name)))return target;target=parentSpace(target);}return null;}
    function callLegacy(target,name,args=[]){
      if(!target||!alive(target))return;
      if(buttonCallbacks.has(name)&&!as2Input(target).enabled)return;
      const ref=referenceOf(target),record=legacy.get(ref.key+'\u0000'+ref.lifetime);
      for(const fn of authoredHandlersFor(record,name)){
        if(alive(target))Reflect.apply(fn,authoredReceiver(target),args);
      }
      const fn=callback(record,name);
      if(fn&&alive(target))Reflect.apply(fn,target,args);
    }
    let buttonOver=null,buttonPressed=null;
    function authoredButton(target){for(let current=target;current&&current!==getStage()&&alive(current);current=parentSpace(current))if(descriptor(current).owner==='button'&&as2Input(current).enabled&&nativeInput(current).button_enabled!==false)return current;return null;}
    function buttonState(target,state){if(target&&alive(target))player.object_button_state?.(referenceOf(target).key,state);}
    function movieClipPointer(type,target){
      if(typeof player.object_movieclip_pointer!=='function')throw new Error('Rust MovieClip button-state services are unavailable; rebuild and re-export this project.');
      const key=target&&target!==getStage()&&alive(target)?referenceOf(target).key:'null';
      try{return player.object_movieclip_pointer(type,key);}
      catch(error){throw error instanceof Error?error:new Error(String(error),{cause:error});}
    }
    function pointer(type,target,event={}){
      prune();
      // Rust owns MovieClip eligibility, pointer ownership and label selection.
      // This runs alongside the existing authored Button and AS2 callback paths;
      // enabled=false never suppresses ordinary mouse or keyboard dispatch.
      if(type==='mouseMove'||((type==='mouseDown'||type==='mouseUp')&&(event.button===undefined||event.button===0)))movieClipPointer(type,target);
      if(['mouseMove','mouseDown','mouseUp'].includes(type)){
        const next=authoredButton(target);
        if(buttonOver!==next){buttonState(buttonOver,0);buttonOver=next;}
        const menuMode=btn=>Boolean(btn&&(as2Input(btn).track_as_menu||nativeInput(btn).track_as_menu));
        const menuTransfer=(a,b)=>as2Input(a,{op:'menu_transfer',target:referenceOf(b).objectRef})||(menuMode(a)&&menuMode(b));
        if(type==='mouseMove'&&buttonPressed&&next&&buttonPressed!==next&&menuTransfer(buttonPressed,next)){buttonState(buttonPressed,0);buttonPressed=next;}
        if(type==='mouseMove'&&buttonPressed&&!next&&menuMode(buttonPressed)){buttonState(buttonPressed,0);buttonPressed=null;}
        if(type==='mouseMove'&&!buttonPressed&&((event.buttons??0)&1)&&next&&menuMode(next))buttonPressed=next;
        if(type==='mouseDown'&&(event.button===undefined||event.button===0))buttonPressed=next;
        if(type==='mouseUp'&&(event.button===undefined||event.button===0)){buttonState(buttonPressed,buttonPressed===next?1:0);buttonPressed=null;}
        buttonState(next,buttonPressed===next?2:buttonPressed?0:1);
      }
      if(type==='click'&&target&&target!==getStage()&&descriptor(target).owner==='text'){
        const key=referenceOf(target).key,pt=mousePoint(target),hit=getText()?.linkAt?.(key,pt);
        if(!isStaticTextNode(descriptor(target))&&hit&&/^event:/i.test(hit.url)){onTextLink?.(target,hit.url.slice(6));return;}
        if(getAS2Text()?.link(key,pt,event))return;
        if(hit?.url&&!/^(?:event|asfunction):/i.test(hit.url)){
          const net=getNet();
          if(net?.navigateToURL&&net?.URLRequest)net.navigateToURL(new net.URLRequest(hit.url),hit.target||null);
        }
        return;
      }
      if(type==='mouseWheel'&&target&&target!==getStage()&&descriptor(target).owner==='text'){getAS2Text()?.wheel(referenceOf(target).key,event);return;}
      if(type==='keyDown' ||type==='keyUp'){
        if(target&&target!==getStage())callLegacy(target,type==='keyDown'?'onKeyDown':'onKeyUp');
        for(const record of [...legacy.values()]){
          if(!alive(record.target))continue;
          const node=descriptor(record.target);
          if(node.on_stage===false)continue;
          const clipHandlers=record.authoredClip?.get(type);
          if(clipHandlers){
            for(const fn of [...clipHandlers]){
              if(alive(record.target))Reflect.apply(fn,authoredReceiver(record.target),[]);
            }
          }
          if(type==='keyDown'&&record.authoredButton?.length&&node.effective_visible!==false&&as2Input(record.target).enabled&&(node.owner==='button'?nativeInput(record.target).button_enabled!==false:nativeInput(record.target).movieclip_enabled!==false)){
            for(const entry of [...record.authoredButton]){
              if(entry.event==='keyPress'&&matchFlashKeyPress(entry.key,event)&&alive(record.target)){
                Reflect.apply(entry.fn,authoredReceiver(record.target),[]);
              }
            }
          }
        }
        if(type==='keyDown'&&(event.key==='Tab'||event.keyCode===9))as2Tab(event);return;
      }
      const broadcast={mouseDown:'onMouseDown',mouseMove:'onMouseMove',mouseUp:'onMouseUp'}[type];
      if(broadcast)for(const record of [...legacy.values()])if(alive(record.target)&&descriptor(record.target).on_stage)callLegacy(record.target,broadcast);
      if(type==='mouseMove'&&pressed&&alive(pressed)){
        const next=callbackOwner(target,[...buttonCallbacks]);
        if(next&&next!==pressed&&as2Input(pressed,{op:'menu_transfer',target:referenceOf(next).objectRef})){
          const old=pressed,wasInside=pressedInside;pressed=next;pressedInside=true;if(wasInside)callLegacy(old,'onDragOut');if(pressed===next&&alive(next))callLegacy(next,'onDragOver');
        }
        if(!pressed||!alive(pressed)){pressed=null;pressedInside=false;return;}
        const inside=Boolean(target&&target!==getStage()&&alive(target)&&descendant(descriptor(target),descriptor(pressed),nodes()));
        if(inside!==pressedInside){pressedInside=inside;callLegacy(pressed,inside?'onDragOver':'onDragOut');}
      }
      if(type==='mouseMove'||type==='mouseDown'){const next=callbackOwner(target,[...buttonCallbacks]);if(next!==hovered){const old=hovered;hovered=next;callLegacy(old,'onRollOut');if(hovered===next)callLegacy(next,'onRollOver');}}
      if(type==='mouseDown'&&(event.button===undefined||event.button===0)){pressed=callbackOwner(target,[...buttonCallbacks]);pressedInside=Boolean(pressed);callLegacy(pressed,'onPress');}
      if(type==='mouseUp'&&(event.button===undefined||event.button===0)){const old=pressed;pressed=null;pressedInside=false;if(old&&alive(old)){const inside=target&&target!==getStage()&&alive(target)&&descendant(descriptor(target),descriptor(old),nodes());callLegacy(old,inside?'onRelease':'onReleaseOutside');}}
    }
    function cancelPointer(){const changed=movieClipPointer('cancel',null);buttonState(buttonOver,0);buttonState(buttonPressed,0);buttonOver=null;buttonPressed=null;dragging=null;pressed=null;hovered=null;pressedInside=false;return changed;}
    function as2FocusBounds(){
      const stage=getStage(),target=stage?.focus;
      if(!target||target===stage||!alive(target))return null;
      const reason=getStageHost()?.focusReason?.()??null;
      if(reason==='mouse')return null;
      const node=descriptor(target);
      if(as2TabActive&&['movie_clip','button'].includes(node.owner)){
        const pref=as2Input(target).focus_rect,globalPref=typeof player.as2_settings_command==='function'&&as2Settings().focus_rect;
        if((pref??globalPref)!==true)return null;
        const rect=bounds(target,stage,true);
        return {x:rect.x,y:rect.y,width:rect.width,height:rect.height};
      }
      if(!as2TabActive&&interactiveOwners.includes(node.owner)&&!isStaticTextNode(node)){
        const objPref=inputOf(node)?.focus_rect;
        if(node.owner==='text'&&objPref!==true)return null;
        if(objPref!==true&&reason!=='key')return null;
        const stagePref=stage?.stageFocusRect??true;
        if((objPref??stagePref)!==true)return null;
        const rect=bounds(target,stage,true);
        return {x:rect.x,y:rect.y,width:rect.width,height:rect.height};
      }
      return null;
    }
    function handCursor(target){const isEnabled=cur=>typeof player.as2_input_command==='function'?as2Input(cur).enabled:true;for(let current=target;current&&current!==getStage()&&alive(current);current=parentSpace(current)){const node=descriptor(current),inp=inputOf(node),ref=referenceOf(current),record=legacy.get(ref.key+'\u0000'+ref.lifetime);if(node.owner==='text'&&isEnabled(current)){const field=getText()?.info?.(ref.key);if(field?.format?.url||field?.format_runs?.some(r=>r.format?.url)||(field?.html&&/<a\s/i.test(field.text||'')))return true;}if(inp?.use_hand_cursor&&(node.owner!=='movie_clip'||inp.movieclip_enabled!==false)&&(node.owner!=='button'||inp.button_enabled!==false)&&(inp.button_mode||[...buttonCallbacks].some(name=>hasCallback(record,name)))&&isEnabled(current))return true;}return false;}
    function methods(target) {
      const {owner,staticText}=ownerInfo(target);
      const result={
        getDepth:()=>{ownerInfo(target);return player.as2_get_depth(referenceOf(target).key);},
        hitTestPoint:(x,y,shape=false)=>hitTestPoint(target,x,y,shape),hitTestObject:other=>hitTestObject(target,other),
        hitTest:(...args)=>args.length===1?hitTestObject(target,args[0]):hitTestPoint(target,args[0],args[1],args[2]??false),
        getBounds: space=>bounds(target,space===undefined?target:space,true),
        getRect: space=>bounds(target,space===undefined?target:space,false),
        localToGlobal: value=>convert(target,value,true),
        globalToLocal: value=>convert(target,value,false),
        local3DToGlobal: point3d=>{descriptor(target);const host=getFte3D();if(!host)throw new Error('3D display runtime is missing.');return host.local3DToGlobal(target,point3d);},
        globalToLocal3D: pt=>{descriptor(target);const host=getFte3D();if(!host)throw new Error('3D display runtime is missing.');return host.globalToLocal3D(target,pt);},
      };
      if(interactiveOwners.includes(owner)&&!staticText){
        result.requestSoftKeyboard=()=>{descriptor(target);return getFte3D()?Boolean(getFte3D().requestSoftKeyboard(target)):true;};
      }
      if(containerOwners.includes(owner))Object.assign(result,{
        getChildAt: index=>{requireContainer(target);const list=children(target);if(!Number.isInteger(index)||index<0||index>=list.length)throw new RangeError('Child index is outside this container.');return nodeProxy(list[index]);},
        getChildByName: name=>{requireContainer(target);const child=childByName(target,name);return child?nodeProxy(child):null;},
        getChildIndex: child=>{requireContainer(target);const node=descriptor(child),index=children(target).findIndex(candidate=>nodeKey(candidate)===nodeKey(node));if(index<0)throw new RangeError('Object is not a direct child of this container.');return index;},
        contains: child=>{requireContainer(target);const parent=descriptor(target),node=descriptor(child);return descendant(node,parent,nodes());},
        getObjectsUnderPoint: pt=>{
          requireContainer(target);
          if(!Point.__nfIs(pt))throw new TypeError('DisplayObjectContainer.getObjectsUnderPoint requires a flash.geom.Point.');
          const px=Number(pt.x),py=Number(pt.y);
          if(!Number.isFinite(px)||!Number.isFinite(py))return [];
          const snap=snapshot();
          const list=snap.objects,source=descriptor(target,list),matches=[];
          for(const node of list){
            if(!descendant(node,source,list)||node.effective_visible===false)continue;
            if(node.clip_ids?.length&&clipsContain&&!clipsContain(snap,node.clip_ids,px,py))continue;
            if(leafHit(node,px,py)&&!isNodeInaccessible(node,list))matches.push(nodeProxy(node));
          }
          return matches;
        },
        areInaccessibleObjectsUnderPoint: pt=>{
          requireContainer(target);
          if(!Point.__nfIs(pt))throw new TypeError('DisplayObjectContainer.areInaccessibleObjectsUnderPoint requires a flash.geom.Point.');
          const px=Number(pt.x),py=Number(pt.y);
          if(!Number.isFinite(px)||!Number.isFinite(py))return false;
          const snap=snapshot();
          const list=snap.objects,source=descriptor(target,list);
          for(const node of list){
            if(!descendant(node,source,list)||node.effective_visible===false)continue;
            if(node.clip_ids?.length&&clipsContain&&!clipsContain(snap,node.clip_ids,px,py))continue;
            if(leafHit(node,px,py)&&isNodeInaccessible(node,list))return true;
          }
          return false;
        },
      });
      if(as2) {
        for(const name of ['getBounds','getRect'])as2.register(result[name],target,name,space=>{
          const destination=space===undefined?target:resolveTarget(space,target);
          if(!destination)throw new ReferenceError('AS2 bounds target path was not found.');
          const box=bounds(target,destination,name==='getBounds');return {xMin:box.x,yMin:box.y,xMax:box.x+box.width,yMax:box.y+box.height};
        });
        for(const name of ['localToGlobal','globalToLocal'])as2.register(result[name],target,name,value=>{
          if(value===null||typeof value!=='object')throw new TypeError('AS2 coordinate conversion requires a point object.');
          const position=convert(target,value,name==='localToGlobal');value.x=position.x;value.y=position.y;
        });
      }
      if(dragOwners.has(owner)){
        result.startDrag=(lockCenter=false,bounds=null)=>startDrag(target,lockCenter,bounds);
        result.stopDrag=()=>stopDrag(target);
        result.startTouchDrag=(touchPointID,lockCenter=false,bounds=null)=>{
          if(!Number.isInteger(Number(touchPointID)))throw new TypeError('Sprite.startTouchDrag requires an integer touchPointID.');
          touchDragId=Number(touchPointID)|0;
          startDrag(target,lockCenter,bounds);
        };
        result.stopTouchDrag=touchPointID=>{
          if(!Number.isInteger(Number(touchPointID)))throw new TypeError('Sprite.stopTouchDrag requires an integer touchPointID.');
          if(touchDragId===null||touchDragId===(Number(touchPointID)|0)){touchDragId=null;stopDrag(target);}
        };
        if(as2)as2.register(result.startDrag,target,'startDrag',(lockCenter=false,...limits)=>{if(limits.length!==0&&limits.length!==4)throw new TypeError('AS2 startDrag requires lockCenter and optional left,top,right,bottom.');let bounds=null;if(limits.length){const[left,top,right,bottom]=limits;if(!limits.every(Number.isFinite)||right<left||bottom<top)throw new RangeError('AS2 drag bounds require ordered finite coordinates.');bounds=new Rectangle(left,top,right-left,bottom-top);}startDrag(target,lockCenter,bounds);});
      }
      if(graph&&containerOwners.includes(owner))Object.assign(result,containerMethods(target));
      if(graph&&owner==='movie_clip')Object.assign(result,legacyDrawing(target));
      if(owner==='movie_clip'){
        result.getURL=(url,window,method)=>{descriptor(target);const net=getNet();if(!net)throw new Error('Browser navigation requires the publication network service.');return net.getURL(target,url,window,method);};
        for(const name of ['loadMovie','unloadMovie','getBytesLoaded','getBytesTotal'])result[name]=(...args)=>{const loader=getLoader();if(!loader)throw new Error('MovieClip image methods require the publication Loader service.');return loader.as2MovieMethods(target)[name](...args);};
      }
      if(graph&&owner==='loader')Object.assign(result,getLoader().methods(target));
      if(graph&&owner==='text_line'&&getFte3D())Object.assign(result,getFte3D().textLineMethods(target));
      if(graph&&owner==='morph_shape'&&getFte3D())Object.assign(result,getFte3D().morphShapeMethods(target));
      if(graph&&owner==='video'&&getVideo())Object.assign(result,getVideo().methods(target));
      if(owner==='text'&&!staticText&&getText()){
        Object.assign(result,getText().methods(referenceOf(target).key));
        result.replaceSel=result.replaceSelectedText;
        result.removeTextField=()=>{
          const node=descriptor(target);
          if(node.authored_path!=null||node.source_path?.length)throw new TypeError('AS2 removeTextField cannot remove authored text fields.');
          const parent=parentSpace(target);
          if(parent&&parent!==getStage())containerMethods(parent).removeChild(target);
          else throw new TypeError('removeTextField requires an attached runtime-created TextField; authored fields cannot be removed.');
        };
      }
      else if(owner==='text'&&!staticText)Object.assign(result,{
        appendText:value=>{if(typeof value!=='string')throw new TypeError('appendText currently requires a string.');writeText(target,textValue(textKind(target).text)+value);},
        replaceText:(begin,end,value)=>{
          const text=textValue(textKind(target).text);
          if(!Number.isInteger(begin)||!Number.isInteger(end)||begin<0||end<begin||end>text.length)throw new RangeError('replaceText requires an ordered UTF-16 range within the current text.');
          if(typeof value!=='string')throw new TypeError('replaceText currently requires string replacement text.');
          writeText(target,text.slice(0,begin)+value+text.slice(end));
        },
        getLineText:index=>lineText(target,index),
        getLineLength:index=>lineText(target,index).length,
      });
      return result;
    }
    const knownDisplayNames=new Set([
      '_lockroot',
      '_target','_framesloaded','_url','_focusrect',
      ...Object.keys(inputNames),
      'accessibilityProperties','contextMenu','accessibilityImplementation',
      'needsSoftKeyboard','softKeyboardInputAreaOfInterest',
      'mouseX','mouseY','_xmouse','_ymouse',
      'enabled','trackAsMenu','soundTransform','textSnapshot',
      'upState','overState','downState','hitTestState',
      'dropTarget','_droptarget',
      'z','scaleZ','rotationX','rotationY','rotationZ','blendShader',
      'filters','blendMode','cacheAsBitmap','opaqueBackground','scale9Grid',
      'loaderInfo','content','contentLoaderInfo','uncaughtErrorEvents',
      'transform','mask','scrollRect',
      'bitmapData','smoothing','pixelSnapping',
      ...textProperties,...unsupportedText,
      'name','_name','numChildren','width','_width','height','_height','stage','graphics',
    ]);
    function get(target,name) {
      const {owner,staticText}=ownerInfo(target);
      if(!knownDisplayNames.has(name)&&!['text','video','text_line','morph_shape'].includes(owner))return UNHANDLED;
      if(name==='graphics'&&graph&&['movie_clip','sprite','shape'].includes(owner))return graphics(target);
      if(name==='_target'){ownerInfo(target);return player.as2_target_path(referenceOf(target).key,true);}
      if(name==='_framesloaded')return descriptor(target).total_frames;
      if(name==='_url'){descriptor(target);const loadedUrl=getLoader()?.urlForDisplay?.(target);if(loadedUrl)return loadedUrl;if(!global.location)throw new TypeError('AS2 _url requires a browser publication URL.');return global.location.href;}
      if(name==='_lockroot'&&owner==='movie_clip')return as2Ref(target,name).get();
      if(name==='_focusrect'&&['movie_clip','button'].includes(owner)){const value=as2Input(target).focus_rect;return value===null?undefined:value;}

      if(Object.hasOwn(inputNames,name)){if(staticText||!ownsInputProperty(owner,name))return UNHANDLED;descriptor(target);const input=nativeInput(target);return name==='hitArea'?(input.hit_area?proxyForRef(input.hit_area):null):input[inputNames[name]];}
      if(name==='accessibilityProperties'){descriptor(target);return accProps.get(target)??null;}
      if(name==='contextMenu'||name==='accessibilityImplementation'){if(staticText||!interactiveOwners.includes(owner))return UNHANDLED;descriptor(target);return (name==='contextMenu'?contextMenus:accessImpls).get(target)??null;}
      if(name==='needsSoftKeyboard'){if(staticText||!interactiveOwners.includes(owner))return UNHANDLED;descriptor(target);return getFte3D()?getFte3D().displayGet(target,name):Boolean(softKeyboardNeeds.get(target));}
      if(name==='softKeyboardInputAreaOfInterest'){if(staticText||!interactiveOwners.includes(owner))return UNHANDLED;descriptor(target);if(getFte3D())return getFte3D().displayGet(target,name);const r=softKeyboardRects.get(target);return r?new Rectangle(r.x,r.y,r.width,r.height):null;}
      if(['mouseX','mouseY','_xmouse','_ymouse'].includes(name)){const p=mousePoint(target);return name==='mouseX'||name==='_xmouse'?p.x:p.y;}
      if(name==='enabled'&&owner==='movie_clip')return nativeInput(target).movieclip_enabled!==false;
      if(name==='trackAsMenu'&&owner==='movie_clip')return Boolean(nativeInput(target).track_as_menu);
      if(name==='soundTransform'&&spriteOwners.includes(owner)){
        descriptor(target);
        const ST=getAudio()?.SoundTransform;if(!ST)throw new Error('Sprite.soundTransform requires the audio host.');
        const rec=spriteSoundTransforms.get(target)||{volume:1,pan:0};
        return new ST(rec.volume,rec.pan);
      }
      if(name==='textSnapshot'&&containerOwners.includes(owner)){
        descriptor(target);
        const text=getText();if(!text?.snapshotFor)throw new Error('DisplayObjectContainer.textSnapshot requires the shared text service.');
        return text.snapshotFor(referenceOf(target).key);
      }
      if(owner==='button'){
        if(name==='enabled')return nativeInput(target).button_enabled!==false;
        if(name==='trackAsMenu')return Boolean(nativeInput(target).track_as_menu);
        if(['upState','overState','downState','hitTestState'].includes(name)){
          descriptor(target);
          const slotIdx={upState:0,overState:1,downState:2,hitTestState:3}[name];
          if(typeof player.object_button_slot_json==='function'){
            const ref=JSON.parse(player.object_button_slot_json(referenceOf(target).key,slotIdx));
            const val=ref?proxyForRef(ref):null;
            buttonRecord(target)[name]=val;
            return val;
          }
          return buttonRecord(target)[name];
        }
        if(name==='soundTransform'){
          descriptor(target);const ST=getAudio()?.SoundTransform;if(!ST)throw new Error('SimpleButton.soundTransform requires the audio host.');
          if(typeof player.object_button_sound_transform_json==='function'){
            const [vol,pan]=JSON.parse(player.object_button_sound_transform_json(referenceOf(target).key));
            return new ST(vol,pan);
          }
          const rec=buttonRecord(target);return new ST(rec.volume,rec.pan);
        }
      }
      if(name==='dropTarget'||name==='_droptarget'){descriptor(target);const dropped=drops.get(target);return name==='_droptarget'?legacyPath(dropped):dropped&&alive(dropped)?dropped:null;}
      if(owner==='text_line'&&getFte3D()){
        const tlVal=getFte3D().textLineGet(target,name);
        if(tlVal!==undefined)return tlVal;
      }
      if(owner==='morph_shape'&&getFte3D()){
        const msVal=getFte3D().morphShapeGet(target,name);
        if(msVal!==undefined)return msVal;
      }
      if(['z','scaleZ','rotationX','rotationY','rotationZ','blendShader'].includes(name)){
        descriptor(target);return getFte3D()?.displayGet(target,name);
      }
      if(['needsSoftKeyboard','softKeyboardInputAreaOfInterest'].includes(name)){
        if(staticText||!interactiveOwners.includes(owner))return UNHANDLED;descriptor(target);
        return getFte3D()?.displayGet(target,name);
      }
      if(owner==='video'&&getVideo()){const host=getVideo(),value=host.get(target,name);if(value!==host.UNHANDLED)return value;}
      if(name==='filters'){
        ownerInfo(target);const host=getFilters();if(!host)throw new Error('Display filters require the shared filter runtime. Re-export this project.');
        return host.fromSpecs(JSON.parse(player.object_filters(referenceOf(target).key)));
      }
      if(['blendMode','cacheAsBitmap','opaqueBackground'].includes(name)){
        ownerInfo(target);
        const key=referenceOf(target).key;
        if(name==='blendMode'&&getFte3D()?.isBlendModeShaderActive(target))return 'shader';
        if(name==='cacheAsBitmap'&&typeof player.object_filters==='function'){
          try{if(JSON.parse(player.object_filters(key)).length>0)return true;}catch(_){}
          if(explicitBitmapCache.has(key))return explicitBitmapCache.get(key);
        }
        if(typeof player.as2_render_command!=='function')return name==='blendMode'?'normal':name==='cacheAsBitmap'?false:null;
        return JSON.parse(player.as2_render_command(key,JSON.stringify({op:'get',as3:true})))[name];
      }
      if(name==='scale9Grid'){
        ownerInfo(target);
        if(typeof player.as2_render_command!=='function')return null;
        const grid=JSON.parse(player.as2_render_command(referenceOf(target).key,JSON.stringify({op:'get',as3:true}))).scale9Grid;
        return grid?new Rectangle(grid[0],grid[1],grid[2],grid[3]):null;
      }
      if(name==='loaderInfo'){ownerInfo(target);return getLoader()?.infoForDisplay(target)||null;}
      if(['content','contentLoaderInfo','uncaughtErrorEvents'].includes(name)&&owner==='loader')return getLoader().get(target,name);
      if(name==='transform')return transform(target);
      if(name==='mask'){
        ownerInfo(target);
        const key=referenceOf(target).key;
        if(extMasks.has(key)){
          const mKey=extMasks.get(key);
          if(player.object_alive(mKey))return proxyForRef(JSON.parse(mKey));
          extMasks.delete(key);
        }
        const value=JSON.parse(player.object_mask(key));
        return value===null?null:proxyForRef(value);
      }
      if(name==='scrollRect'){
        ownerInfo(target);const value=JSON.parse(player.object_scroll_rect(referenceOf(target).key));
        return value===null?null:new Rectangle(value.x,value.y,value.width,value.height);
      }
      if(owner==='text'&&staticText){
        if(name==='text')return textValue(descriptor(target).kind.text);
      }else if(getText()&&owner==='text'){
        const text=getText(),value=text.get(referenceOf(target).key,name);if(value!==text.UNHANDLED)return value;
      }
      if(['bitmapData','smoothing','pixelSnapping'].includes(name)&&owner==='bitmap'){
        descriptor(target);
        const key=referenceOf(target).key;
        if(name==='bitmapData'){const ref=JSON.parse(player.object_bitmap(key));return ref?getBitmap().fromRef(ref):null;}
        return name==='smoothing'?player.object_smoothing(key):player.object_pixel_snapping(key);
      }
      if(textProperties.has(name)||unsupportedText.has(name)) {
        if(owner==='text'&&!staticText) {
          const node=descriptor(target);
          if(unsupportedText.has(name))throw new TypeError(`TextField.${name} is not implemented in the plain-text profile. This TextField API is outside the current uniform text profile.`);
          const kind=node.kind,text=textValue(kind.text),lines=text.split('\r');
          if(name==='text')return text;
          if(name==='textColor')return kind.color[0]*65536+kind.color[1]*256+kind.color[2];
          if(name==='length')return text.length;
          if(name==='numLines')return lines.length;
          // These are the current Canvas renderer's unwrapped logical metrics,
          // not Flash's font-engine measurements or a TextFormat layout box.
          if(name==='textHeight')return lines.length*kind.font_size*1.2;
          let width=0;for(const line of lines)width=Math.max(width,measureText(line,kind));return width;
        }
      }
      if(name==='name'||name==='_name')return descriptor(target).name;
      if(name==='numChildren'){if(!containerOwners.includes(owner))return UNHANDLED;return children(target).length;}
      if(name==='width'||name==='_width'||name==='height'||name==='_height'){
        const isWidth=name.includes('width'),node=descriptor(target);
        if(nonAxisAligned(node)){
          const local=bounds(target,target,true),m=node.local_matrix||matrix(node.transform);
          return isWidth?Math.abs(m[0])*local.width+Math.abs(m[2])*local.height:Math.abs(m[1])*local.width+Math.abs(m[3])*local.height;
        }
        return isWidth?bounds(target,parentSpace(target),true).width:bounds(target,parentSpace(target),true).height;
      }
      if(name==='stage') {return descriptor(target).on_stage===false?null:getStage();}
      if(name==='graphics'&&graph&&['movie_clip','sprite','shape'].includes(owner))return graphics(target);
      return UNHANDLED;
    }
    function set(target,name,value) {
      const {owner,staticText}=ownerInfo(target);
      if(!knownDisplayNames.has(name)&&!['text','video','text_line','morph_shape'].includes(owner))return false;
      if(name==='_lockroot'&&owner==='movie_clip'){as2Ref(target,name).set(value);return true;}
      if(name==='_focusrect'&&['movie_clip','button'].includes(owner)){as2Input(target,{op:'set',name:'_focusrect',value:value===undefined?null:value});as2TabActive=true;return true;}
      if(name==='enabled'&&owner==='movie_clip'){inputWrite(target,name,value);return true;}
      if(name==='trackAsMenu'&&owner==='movie_clip'){inputWrite(target,'track_as_menu',value);return true;}
      if(name==='soundTransform'&&spriteOwners.includes(owner)){
        descriptor(target);
        const ST=getAudio()?.SoundTransform;if(!ST||!ST.__nfIs(value))throw new TypeError('Sprite.soundTransform requires a SoundTransform.');
        spriteSoundTransforms.set(target,{volume:value.volume,pan:value.pan});return true;
      }
      if(name==='textSnapshot'&&containerOwners.includes(owner))throw new TypeError('DisplayObjectContainer.textSnapshot is read-only.');
      if(owner==='button'){
        if(name==='enabled'){
          inputWrite(target,'button_enabled',value);
          if(!value){
            if(buttonOver===target)buttonOver=null;
            if(buttonPressed===target)buttonPressed=null;
            buttonState(target,0);
          }
          return true;
        }
        if(name==='trackAsMenu'){inputWrite(target,'track_as_menu',value);return true;}
        if(['upState','overState','downState','hitTestState'].includes(name)){
          descriptor(target);validateButtonState(value);
          if(value!==null){
            descriptor(value);
            const curParent=parentSpace(value);
            if(curParent&&curParent!==getStage()&&curParent!==target&&containerOwners.includes(ownerOf(curParent))){
              containerMethods(curParent).removeChild(value);
            }
          }
          const slotIdx={upState:0,overState:1,downState:2,hitTestState:3}[name];
          if(typeof player.object_set_button_slot==='function'){
            try{player.object_set_button_slot(referenceOf(target).key,slotIdx,value===null?'null':referenceOf(value).key);}
            catch(error){const err=new RangeError(String(error));err.name='ArgumentError';throw err;}
          }
          buttonRecord(target)[name]=value;
          return true;
        }
        if(name==='soundTransform'){
          descriptor(target);const ST=getAudio()?.SoundTransform;if(!ST||!ST.__nfIs(value))throw new TypeError('SimpleButton.soundTransform requires a SoundTransform.');
          const rec=buttonRecord(target);rec.volume=value.volume;rec.pan=value.pan;
          if(typeof player.object_set_button_sound_transform==='function'){
            player.object_set_button_sound_transform(referenceOf(target).key,value.volume,value.pan);
          }
          return true;
        }
      }
      if(name==='accessibilityProperties'){descriptor(target);if(value!==null&&value!==undefined&&typeof value!=='object')throw new TypeError('DisplayObject.accessibilityProperties requires an AccessibilityProperties or null.');if(value===null||value===undefined)accProps.delete(target);else accProps.set(target,value);invalidateDisplayCaches();return true;}
      if(name==='contextMenu'||name==='accessibilityImplementation'){if(staticText||!interactiveOwners.includes(owner))return false;descriptor(target);if(value!==null&&value!==undefined&&typeof value!=='object')throw new TypeError(`${name} requires an Object or null.`);if(name==='accessibilityImplementation'&&value)hasCustomAccessibility=true;(name==='contextMenu'?contextMenus:accessImpls).set(target,value??null);invalidateDisplayCaches();return true;}
      if(name==='needsSoftKeyboard'){if(staticText||!interactiveOwners.includes(owner))return false;descriptor(target);if(typeof value!=='boolean')throw new TypeError('InteractiveObject.needsSoftKeyboard requires a Boolean.');if(getFte3D())return Boolean(getFte3D().displaySet(target,name,value));softKeyboardNeeds.set(target,value);invalidateDisplayCaches();return true;}
      if(name==='softKeyboardInputAreaOfInterest'){if(staticText||!interactiveOwners.includes(owner))return false;descriptor(target);if(value!==null&&!Rectangle.__nfIs(value))throw new TypeError('InteractiveObject.softKeyboardInputAreaOfInterest requires a Rectangle or null.');if(getFte3D())return Boolean(getFte3D().displaySet(target,name,value));softKeyboardRects.set(target,value===null?null:{x:value.x,y:value.y,width:value.width,height:value.height});invalidateDisplayCaches();return true;}
      if(Object.hasOwn(inputNames,name)){if(staticText||!ownsInputProperty(owner,name))return false;inputWrite(target,name,value);return true;}
      if(['mouseX','mouseY','_xmouse','_ymouse','dropTarget','_droptarget','_target','_framesloaded','_url'].includes(name))throw new TypeError(`${name} is read-only.`);
      if(owner==='text_line'&&getFte3D()?.textLineSet(target,name,value))return true;
      if(owner==='morph_shape'&&getFte3D()?.morphShapeSet(target,name,value))return true;
      if(['z','scaleZ','rotationX','rotationY','rotationZ','blendShader'].includes(name)){
        descriptor(target);
        const ok=Boolean(getFte3D()?.displaySet(target,name,value));
        if(ok&&name==='blendShader')invalidateDisplayCaches();
        return ok;
      }
      if(['needsSoftKeyboard','softKeyboardInputAreaOfInterest'].includes(name)){
        if(staticText||!interactiveOwners.includes(owner))return false;descriptor(target);
        return Boolean(getFte3D()?.displaySet(target,name,value));
      }
      if(owner==='video'&&getVideo()&&getVideo().set(target,name,value))return true;
      if(name==='filters'){
        descriptor(target);const host=getFilters();if(!host)throw new Error('Display filters require the shared filter runtime. Re-export this project.');
        const specs=host.toSpecs(value);beforeFilters(target,specs);
        try{player.object_set_filters(referenceOf(target).key,JSON.stringify(specs));}
        catch(error){throw error instanceof Error?error:new RangeError(String(error));}
        return true;
      }
      if(['blendMode','cacheAsBitmap','opaqueBackground'].includes(name)){
        descriptor(target);
        const key=referenceOf(target).key;
        let effectiveValue=value;
        if(name==='blendMode'){
          if(value==='shader'){
            if(!getFte3D()?.hasBlendShader(target)){
              const err=new RangeError('DisplayObject.blendMode = BlendMode.SHADER requires blendShader to be assigned first.');
              err.name='ArgumentError';throw err;
            }
            getFte3D().getBlendShaderSpecForDrawable?.(target);
            getFte3D().setBlendModeShaderActive(target,true);
            effectiveValue='layer';
          }else{
            getFte3D()?.setBlendModeShaderActive(target,false);
          }
        }
        if(name==='cacheAsBitmap'){
          if(typeof value!=='boolean')throw new TypeError('DisplayObject.cacheAsBitmap requires a Boolean.');
          explicitBitmapCache.set(key,value);
          if(value===false&&typeof player.object_filters==='function'){
            try{
              if(JSON.parse(player.object_filters(key)).length>0){
                try{player.as2_render_command(key,JSON.stringify({op:'set',as3:true,name:'cacheAsBitmap',value:false}));}catch(_){}
                invalidateDisplayCaches();
                return true;
              }
            }catch(_){}
          }
        }
        if(typeof player.as2_render_command!=='function')throw new Error('Display compositing requires the shared Rust render state.');
        let next;
        try{
          next=JSON.parse(player.as2_render_command(key,JSON.stringify({op:'prepare',as3:true,name,value:effectiveValue})));
        }catch(error){
          const msg=String(error);
          if(name==='cacheAsBitmap'&&value===false&&/mask|cache/i.test(msg)){
            const curMask=JSON.parse(player.object_mask(key));
            if(curMask!==null){
              player.object_set_mask(key,'null');
              extMasks.set(key,refKey(curMask));
            }
            for(const n of nodes()){
              const nk=nodeKey(n);
              const nm=JSON.parse(player.object_mask(nk));
              if(nm&&refKey(nm)===key){
                player.object_set_mask(nk,'null');
                extMasks.set(nk,key);
              }
            }
            next=JSON.parse(player.as2_render_command(key,JSON.stringify({op:'prepare',as3:true,name,value:effectiveValue})));
          }else{
            throw error instanceof Error?error:new TypeError(msg);
          }
        }
        if(next.isolated)beforeRaster(target);
        player.as2_render_command(key,JSON.stringify({op:'set',as3:true,name,value:effectiveValue}));
        invalidateDisplayCaches();
        return true;
      }
      if(name==='scale9Grid'){
        descriptor(target);
        if(value!==null&&!Rectangle.__nfIs(value))throw new TypeError('DisplayObject.scale9Grid requires a native Rectangle or null.');
        if(typeof player.as2_render_command!=='function')throw new Error('Display scale9Grid requires the shared Rust render state.');
        const payload=value===null?null:{x:value.x,y:value.y,width:value.width,height:value.height};
        try{player.as2_render_command(referenceOf(target).key,JSON.stringify({op:'set',as3:true,name:'scale9Grid',value:payload}));}
        catch(error){const err=new RangeError(String(error));err.name='ArgumentError';throw err;}
        return true;
      }
      if(name==='loaderInfo'||(['content','contentLoaderInfo','uncaughtErrorEvents'].includes(name)&&owner==='loader'))throw new TypeError(`Display ${name} is read-only.`);
      if(name==='transform'){
        descriptor(target);
        if(!Transform.__nfIs(value))throw new TypeError('DisplayObject.transform requires a flash.geom.Transform.');
        const dst=transform(target);
        const src3d=value.matrix3D;
        if(src3d!==null){
          dst.matrix3D=src3d;
        }else{
          const src2d=value.matrix;
          if(src2d!==null)dst.matrix=src2d;
        }
        dst.colorTransform=value.colorTransform;
        const srcProj=value.perspectiveProjection;
        if(srcProj!==null||dst.perspectiveProjection!==null)dst.perspectiveProjection=srcProj;
        invalidateDisplayCaches();
        return true;
      }
      if(name==='mask'){
        descriptor(target);if(value!==null)descriptor(value);
        const tKey=referenceOf(target).key;
        if(value===null){
          extMasks.delete(tKey);
          player.object_set_mask(tKey,'null');
          invalidateDisplayCaches();
          return true;
        }
        const mRef=referenceOf(value),mKey=mRef.key;
        const list=nodes(),tNode=descriptor(target,list),mNode=descriptor(value,list);
        if(tKey===mKey||descendant(tNode,mNode,list)||descendant(mNode,tNode,list)){
          throw new Error('mask target and source subtrees must not overlap');
        }
        const getMaskKey=k=>{
          if(extMasks.has(k))return extMasks.get(k);
          try{const rm=JSON.parse(player.object_mask(k));return rm?refKey(rm):null;}catch(_){return null;}
        };
        for(let cur=mKey,depth=0;cur;cur=getMaskKey(cur),depth++){
          if(cur===tKey||depth>=32)throw new Error('Runtime mask dependencies are cyclic or exceed 32 levels.');
        }
        for(const [otherT,otherM] of [...extMasks.entries()]){
          if(otherM===mKey)extMasks.delete(otherT);
        }
        let targetIsMaskSource=false;
        for(const [,otherM] of extMasks.entries())if(otherM===tKey)targetIsMaskSource=true;
        const migratedTargets=[];
        for(const n of list){
          const nk=nodeKey(n);
          try{
            const rm=JSON.parse(player.object_mask(nk));
            if(rm&&refKey(rm)===tKey){
              targetIsMaskSource=true;
              migratedTargets.push(nk);
            }
          }catch(_){}
        }
        const maskHasOwnMask=Boolean(getMaskKey(mKey));
        if(!targetIsMaskSource&&!maskHasOwnMask){
          try{
            extMasks.delete(tKey);
            player.object_set_mask(tKey,JSON.stringify(mRef.objectRef));
            invalidateDisplayCaches();
            return true;
          }catch(_){}
        }
        for(const nk of migratedTargets){
          player.object_set_mask(nk,'null');
          extMasks.set(nk,tKey);
        }
        for(const n of list){
          const nk=nodeKey(n);
          try{
            const rm=JSON.parse(player.object_mask(nk));
            if(rm&&refKey(rm)===mKey)player.object_set_mask(nk,'null');
          }catch(_){}
        }
        player.object_set_mask(tKey,'null');
        extMasks.set(tKey,mKey);
        invalidateDisplayCaches();
        return true;
      }
      if(name==='scrollRect'){
        descriptor(target);
        if(value!==null&&!Rectangle.__nfIs(value))throw new TypeError('DisplayObject.scrollRect requires a native Rectangle or null.');
        let rect=null;
        if(value!==null){
          const values=['x','y','width','height'].map(name=>value[name]);
          if(!values.every(value=>typeof value==='number'&&Number.isInteger(value)&&Math.abs(value)<=1e9)||values[2]<0||values[3]<0)throw new RangeError('scrollRect requires integer coordinates within ±1000000000 and nonnegative integer dimensions. Fractional normalization and render-delayed updates are outside this profile.');
          rect={x:values[0],y:values[1],width:values[2],height:values[3]};
        }
        // Shared Rust owns copied state. Every getter also returns a new value;
        // mutating either the assigned Rectangle or a prior read has no effect.
        player.object_set_scroll_rect(referenceOf(target).key,JSON.stringify(rect));return true;
      }
      if(owner==='text'&&staticText){
        if(name==='text')throw new TypeError('StaticText.text is read-only.');
      }else if(getText()&&owner==='text'){
        if((!['width','height','_width','_height'].includes(name)||!nonAxisAligned(descriptor(target)))&&getText().set(referenceOf(target).key,name,value))return true;
      }
      if(['bitmapData','smoothing','pixelSnapping'].includes(name)&&owner==='bitmap'){
        descriptor(target);
        const key=referenceOf(target).key;let accepted;
        if(name==='bitmapData')accepted=player.object_set_bitmap(key,JSON.stringify(value===null?null:getBitmap().refOf(value)));
        else if(name==='smoothing'){if(typeof value!=='boolean')throw new TypeError('Bitmap.smoothing requires a Boolean.');accepted=player.object_set_smoothing(key,value);}
        else {pixelSnapping(value);accepted=player.object_set_pixel_snapping(key,value);}
        if(!accepted)throw new Error(`Cannot set Bitmap.${name} on this display object.`);return true;
      }
      if(textProperties.has(name)||unsupportedText.has(name)) {
        if(owner==='text'&&!staticText) {
          descriptor(target);
          if(unsupportedText.has(name))throw new TypeError(`TextField.${name} is not implemented in the plain-text profile. This TextField API is outside the current uniform text profile.`);
          if(name==='text'){writeText(target,value);return true;}
          if(name==='textColor'){
            if(!Number.isInteger(value)||value<0||value>0xffffff)throw new RangeError('textColor currently requires an RGB integer from 0 through 0xffffff.');
            if(!invoke(target,'set_text_color',value))throw new Error('Runtime rejected textColor on this TextField.');return true;
          }
          throw new TypeError(`TextField.${name} is read-only.`);
        }
      }
      if(name==='name'||name==='_name') {
        ownerInfo(target); if(typeof value!=='string')throw new TypeError('Display name must be a string.');
        if(!invoke(target,'set_name',value))throw new RangeError('Display name must be at most 4096 UTF-8 bytes.');return true;
      }
      if(name==='width'||name==='height'||name==='_width'||name==='_height') {
        const node=descriptor(target);if(name[0]==='_'){value=Number(value);if(!Number.isFinite(value)||value<0)return true;}
        if(!Number.isFinite(value)||value<0)throw new RangeError('Display dimensions must be finite nonnegative numbers.');
        const isWidth=name.includes('width'),local=bounds(target,target,true);
        const lw=local.width,lh=local.height,t=node.transform,m=node.local_matrix||matrix(t);
        const mSx=Math.hypot(m[0],m[1]),mSy=Math.hypot(m[2],m[3]);
        const r=t.rotation*Math.PI/180,y=r+(t.skew||0)*Math.PI/180;
        const ux=mSx>1e-12?Math.abs(m[0])/mSx:Math.abs(Math.cos(r)),uy=mSx>1e-12?Math.abs(m[1])/mSx:Math.abs(Math.sin(r));
        const vx=mSy>1e-12?Math.abs(m[2])/mSy:Math.abs(Math.sin(y)),vy=mSy>1e-12?Math.abs(m[3])/mSy:Math.abs(Math.cos(y));
        const cx=isWidth?ux*lw:uy*lw,cy=isWidth?vx*lh:vy*lh;
        const signX=t.scale_x<0?-1:1,signY=t.scale_y<0?-1:1;
        if(cx<=1e-12&&cy<=1e-12){
          invoke(target,'set_property','scale_x',0);
          invoke(target,'set_property','scale_y',0);
          return true;
        }
        if(cx>1e-12&&cy<=1e-12){
          const reqAbsX=value/cx;
          if(!invoke(target,'set_property','scale_x',signX*reqAbsX))throw new RangeError('Runtime rejected the requested display dimension.');
          return true;
        }
        if(cy>1e-12&&cx<=1e-12){
          const reqAbsY=value/cy;
          if(!invoke(target,'set_property','scale_y',signY*reqAbsY))throw new RangeError('Runtime rejected the requested display dimension.');
          return true;
        }
        const cur=(mSx>1e-12?mSx:Math.abs(t.scale_x))*cx+(mSy>1e-12?mSy:Math.abs(t.scale_y))*cy;
        let nextX,nextY;
        if(cur>1e-12){
          const factor=value/cur;
          nextX=t.scale_x*factor;nextY=t.scale_y*factor;
        }else{
          const u=value/(cx+cy);
          nextX=signX*u;nextY=signY*u;
        }
        if(!invoke(target,'set_property','scale_x',nextX)||!invoke(target,'set_property','scale_y',nextY))throw new RangeError('Runtime rejected the requested display dimension.');
        return true;
      }
      if(name==='numChildren'||name==='stage'||(name==='graphics'&&graph&&['movie_clip','sprite','shape'].includes(owner)))throw new TypeError(`${name} is read-only.`);
      return false;
    }
    function ensureLegacyRecord(target) {
      const ref=referenceOf(target),id=ref.key+'\u0000'+ref.lifetime;
      let record=legacy.get(id);
      if(!record){record={target,ref,handlers:new Map(),dynamic:false,authoredClip:new Map(),authoredButton:[]};legacy.set(id,record);}
      return {id,record};
    }
    function authoredReceiver(target) {
      if(!target||!alive(target))return target;
      if(ownerOf(target)==='button'){
        const parent=parentSpace(target);
        if(parent&&parent!==getStage()&&alive(parent))return parent;
      }
      return target;
    }
    function authoredHandlersFor(record,name) {
      if(!record)return [];
      const out=[];
      const clipName=clipEventForCallback[name];
      if(clipName&&record.authoredClip?.has(clipName))out.push(...record.authoredClip.get(clipName));
      const btnName=buttonEventForCallback[name];
      if(btnName&&record.authoredButton?.length){
        for(const entry of record.authoredButton)if(entry.event===btnName)out.push(entry.fn);
      }
      return out;
    }
    function hasCallback(record,name) {
      return Boolean(authoredHandlersFor(record,name).length||callback(record,name));
    }
    function rebindLegacyEvents(target,visit) {
      const {record}=ensureLegacyRecord(target);
      if(record.authoredVisit===visit)return;
      // All wrappers on this key share a visit. Preserve dynamic callbacks,
      // focus and pointer state across the continuous placement.
      record.authoredVisit=visit;
      record.authoredClip.clear();
      record.authoredButton.length=0;
    }
    function addLegacyEvent(target,kind,event,keySpec,fn) {
      if(!referenceOf(target))throw new TypeError('Legacy event handlers require a live display object.');
      const node=descriptor(target);
      if(kind==='clip'){
        if(node.owner!=='movie_clip')throw new TypeError('onClipEvent requires a MovieClip instance.');
      }else if(kind==='button'){
        if(!['movie_clip','button'].includes(node.owner))throw new TypeError('on(...) requires a Button or MovieClip instance.');
      }else throw new TypeError(`Unsupported legacy event kind '${kind}'.`);
      if(typeof fn!=='function')throw new TypeError('Legacy event handler requires a function.');
      const {record}=ensureLegacyRecord(target);
      if(kind==='clip'){
        let list=record.authoredClip.get(event);
        if(!list){list=[];record.authoredClip.set(event,list);}
        list.push(fn);
        if(event==='load'&&!record.authoredVisit)pendingClipLoads.push({target,fn});
        if(event==='unload')onObserveUnload();
      }else{
        record.authoredButton.push({event,key:keySpec??null,fn});
      }
    }
    function flushClipLoads() {
      while(pendingClipLoads.length){
        const batch=pendingClipLoads.splice(0,pendingClipLoads.length);
        for(const item of batch){
          if(alive(item.target))Reflect.apply(item.fn,authoredReceiver(item.target),[]);
        }
      }
    }
    function notifyData(target) {
      if(!target||!alive(target))return;
      const ref=referenceOf(target),record=ref&&legacy.get(ref.key+'\u0000'+ref.lifetime);
      const handlers=record?.authoredClip?.get('data');
      if(handlers){
        for(const fn of [...handlers]){
          if(alive(target))Reflect.apply(fn,authoredReceiver(target),[]);
        }
      }
      if(alive(target)){
        const handler=target.onData;
        if(typeof handler==='function')Reflect.apply(handler,target,[]);
      }
    }
    function setLegacyCallback(target,name,value) {
      if(target===null||target===undefined||(typeof target!=='object'&&typeof target!=='function'))return value;
      if(!referenceOf(target)){target[name]=value;return value;}
      if(!alive(target))return value;
      const node=descriptor(target);
      if(node.owner==='text'&&['onSetFocus','onKillFocus','onChanged'].includes(name)){target[name]=value;return value;}
      if(!['movie_clip','button'].includes(node.owner))throw new TypeError('AS2 callbacks require a MovieClip or Button instance.');
      if(!callbackNames.has(name))throw new TypeError(`AS2 callback ${name} is not supported yet.`);
      if(value!==null&&value!==undefined&&typeof value!=='function')throw new TypeError(`${name} requires a function or null.`);
      target[name]=value;
      if (name === 'onUnload' && typeof value === 'function') onObserveUnload();
      const {id,record}=ensureLegacyRecord(target);
      if(value==null)record.handlers.delete(name);else record.handlers.set(name,value);
      if(!record.handlers.size&&!record.dynamic&&!record.authoredClip.size&&!record.authoredButton.length)legacy.delete(id);
      return value;
    }
    function refreshLegacyCallbacks(target,as2Class=false) {
      if(!['movie_clip','button'].includes(descriptor(target).owner))return;
      const {record}=ensureLegacyRecord(target);
      record.dynamic=true;record.as2Class=record.as2Class||as2Class;
    }
    function callback(record,name) {
      if(!existingCallbackNames.has(name)&&!record?.as2Class&&!record?.handlers.has(name))return null;
      const handler=record?.dynamic?record.target[name]:record?.handlers.get(name);
      return typeof handler==='function'?handler:null;
    }
    function alive(target){
      const ref=referenceOf(target);
      return !!ref&&((graph?referenceAlive(ref.key):player.lifetime_id(ref.key)===ref.lifetime)||isRetiring(target));
    }
    function prune(){
      for(const [id,record] of legacy){
        if(!alive(record.target)&&!isRetiringReference(record.ref.key))legacy.delete(id);
      }
      if(graph){
        // indexNodes always records an owner for each descriptor. Keep both
        // entries until pending removal callbacks have seen the old placement.
        for(const key of ownerCache.keys()){
          if(referenceAlive(key)||isRetiringReference(key))continue;
          descriptorCache.delete(key);
          ownerCache.delete(key);
        }
      }
      if(dragging&&(!alive(dragging.target)||descriptor(dragging.target).on_stage===false))dragging=null;
      if(pressed&&(!alive(pressed)||descriptor(pressed).on_stage===false))pressed=null;
      if(hovered&&(!alive(hovered)||descriptor(hovered).on_stage===false))hovered=null;
    }
    function enterFrame(){
      prune();
      for(const record of [...legacy.values()]){
        if(!alive(record.target))continue;
        for(const fn of authoredHandlersFor(record,'onEnterFrame')){
          if(alive(record.target))Reflect.apply(fn,authoredReceiver(record.target),[]);
        }
        const handler=callback(record,'onEnterFrame');
        if(handler&&alive(record.target))Reflect.apply(handler,record.target,[]);
      }
    }
    function press(target){
      prune();
      while(target&&referenceOf(target)){
        const ref=referenceOf(target),record=legacy.get(ref.key+'\u0000'+ref.lifetime);
        if(hasCallback(record,'onPress')){callLegacy(target,'onPress');return;}
        target=parentSpace(target);
        if(target===getStage())target=null;
      }
    }
    function pixelSnapping(value){if(!['auto','always','never'].includes(value))throw new TypeError('Bitmap.pixelSnapping requires auto, always or never.');return value;}
    function bitmapArguments(args){
      if(args.length>3)throw new TypeError('Bitmap expects optional bitmapData, pixelSnapping and smoothing.');
      const [data=null,snap='auto',smooth=false]=args;pixelSnapping(snap);if(typeof smooth!=='boolean')throw new TypeError('Bitmap.smoothing requires a Boolean.');
      if(data!==null)getBitmap().refOf(data);return [data,snap,smooth];
    }
    function initializeBitmap(receiver,args){const [data,snap,smooth]=bitmapArguments(args);set(receiver,'bitmapData',data);set(receiver,'pixelSnapping',snap);set(receiver,'smoothing',smooth);}
    function validateButtonState(value){
      if(value===null)return null;
      if(value===getStage()||!builtins['flash.display.DisplayObject'].__nfIs(value))throw new TypeError('SimpleButton state requires a DisplayObject or null.');
      return value;
    }
    function simpleButtonArguments(args){
      if(args.length>4)throw new TypeError('SimpleButton expects at most four optional DisplayObject state arguments.');
      const [up=null,over=null,down=null,hit=null]=args;
      return [validateButtonState(up),validateButtonState(over),validateButtonState(down),validateButtonState(hit)];
    }
    function initializeSimpleButton(receiver,args){
      const [upState,overState,downState,hitTestState]=simpleButtonArguments(args);
      set(receiver,'upState',upState);
      set(receiver,'overState',overState);
      set(receiver,'downState',downState);
      set(receiver,'hitTestState',hitTestState);
      refreshLegacyCallbacks(receiver);
    }
    const solidFillSet=new WeakSet(),gradientFillMap=new WeakMap(),bitmapFillSet=new WeakSet(),endFillSet=new WeakSet(),strokeMap=new WeakMap(),pathMap=new WeakMap(),triPathMap=new WeakMap();
    function finalizeGraphicsType(Type,check){
      Type.__nfIs=check;
      Type.__nfInitialize=()=>{throw new TypeError(`${Type.name} is final and cannot be subclassed.`);};
      Object.defineProperty(Type,Symbol.hasInstance,{value:check});
      return Type;
    }
    class GraphicsSolidFill {
      constructor(color=0,alpha=1.0){
        if(new.target!==GraphicsSolidFill)throw new TypeError('GraphicsSolidFill is final and cannot be subclassed.');
        this.color=Number(color)>>>0;this.alpha=Number(alpha);
        solidFillSet.add(this);return Object.seal(this);
      }
    }
    finalizeGraphicsType(GraphicsSolidFill,v=>solidFillSet.has(v));
    class GraphicsGradientFill {
      constructor(type='linear',colors=null,alphas=null,ratios=null,matrix=null,spreadMethod='pad',interpolationMethod='rgb',focalPointRatio=0.0){
        if(new.target!==GraphicsGradientFill)throw new TypeError('GraphicsGradientFill is final and cannot be subclassed.');
        gradientFillMap.set(this,{type:'linear',spreadMethod:'pad',interpolationMethod:'rgb'});
        this.type=type;this.colors=colors;this.alphas=alphas;this.ratios=ratios;this.matrix=matrix;
        this.spreadMethod=spreadMethod;this.interpolationMethod=interpolationMethod;this.focalPointRatio=Number(focalPointRatio);
        return Object.seal(this);
      }
      get type(){return gradientFillMap.get(this).type;}
      set type(value){const next=String(value);if(next!=='linear'&&next!=='radial'){const err=new RangeError(`GraphicsGradientFill.type is invalid: '${next}'.`);err.name='ArgumentError';throw err;}gradientFillMap.get(this).type=next;}
      get spreadMethod(){return gradientFillMap.get(this).spreadMethod;}
      set spreadMethod(value){const next=String(value);if(!['pad','reflect','repeat'].includes(next)){const err=new RangeError(`GraphicsGradientFill.spreadMethod is invalid: '${next}'.`);err.name='ArgumentError';throw err;}gradientFillMap.get(this).spreadMethod=next;}
      get interpolationMethod(){return gradientFillMap.get(this).interpolationMethod;}
      set interpolationMethod(value){const next=String(value);if(next!=='rgb'&&next!=='linearRGB'){const err=new RangeError(`GraphicsGradientFill.interpolationMethod is invalid: '${next}'.`);err.name='ArgumentError';throw err;}gradientFillMap.get(this).interpolationMethod=next;}
    }
    finalizeGraphicsType(GraphicsGradientFill,v=>gradientFillMap.has(v));
    class GraphicsBitmapFill {
      constructor(bitmapData=null,matrix=null,repeat=true,smooth=false){
        if(new.target!==GraphicsBitmapFill)throw new TypeError('GraphicsBitmapFill is final and cannot be subclassed.');
        if(bitmapData!==null&&!getBitmap()?.BitmapData.__nfIs(bitmapData))throw new TypeError('GraphicsBitmapFill.bitmapData requires BitmapData or null.');
        if(matrix!==null&&!Matrix.__nfIs(matrix))throw new TypeError('GraphicsBitmapFill.matrix requires Matrix or null.');
        this.bitmapData=bitmapData;this.matrix=matrix;this.repeat=Boolean(repeat);this.smooth=Boolean(smooth);
        bitmapFillSet.add(this);return Object.seal(this);
      }
    }
    finalizeGraphicsType(GraphicsBitmapFill,v=>bitmapFillSet.has(v));
    class GraphicsEndFill {
      constructor(){
        if(new.target!==GraphicsEndFill)throw new TypeError('GraphicsEndFill is final and cannot be subclassed.');
        endFillSet.add(this);return Object.seal(this);
      }
    }
    finalizeGraphicsType(GraphicsEndFill,v=>endFillSet.has(v));
    class GraphicsStroke {
      constructor(thickness=NaN,pixelHinting=false,scaleMode='normal',caps='none',joints='round',miterLimit=3.0,fill=null){
        if(new.target!==GraphicsStroke)throw new TypeError('GraphicsStroke is final and cannot be subclassed.');
        strokeMap.set(this,{scaleMode:'normal',caps:'none',joints:'round'});
        this.thickness=Number(thickness);this.pixelHinting=Boolean(pixelHinting);
        this.scaleMode=scaleMode;this.caps=caps;this.joints=joints;
        this.miterLimit=Number(miterLimit);
        if(fill!==null&&!IGraphicsFill.__nfIs(fill))throw new TypeError('GraphicsStroke.fill requires an IGraphicsFill or null.');
        this.fill=fill;
        return Object.seal(this);
      }
      get scaleMode(){return strokeMap.get(this).scaleMode;}
      set scaleMode(value){const next=String(value);if(!['normal','none','vertical','horizontal'].includes(next)){const err=new RangeError(`GraphicsStroke.scaleMode is invalid: '${next}'.`);err.name='ArgumentError';throw err;}strokeMap.get(this).scaleMode=next;}
      get caps(){return strokeMap.get(this).caps;}
      set caps(value){const next=String(value);if(!['none','round','square'].includes(next)){const err=new RangeError(`GraphicsStroke.caps is invalid: '${next}'.`);err.name='ArgumentError';throw err;}strokeMap.get(this).caps=next;}
      get joints(){return strokeMap.get(this).joints;}
      set joints(value){const next=String(value);if(!['round','bevel','miter'].includes(next)){const err=new RangeError(`GraphicsStroke.joints is invalid: '${next}'.`);err.name='ArgumentError';throw err;}strokeMap.get(this).joints=next;}
    }
    finalizeGraphicsType(GraphicsStroke,v=>strokeMap.has(v));
    class GraphicsPath {
      constructor(commands=null,data=null,winding='evenOdd'){
        if(new.target!==GraphicsPath)throw new TypeError('GraphicsPath is final and cannot be subclassed.');
        pathMap.set(this,{winding:'evenOdd'});
        this.commands=commands;this.data=data;this.winding=winding;
        return Object.seal(this);
      }
      get winding(){return pathMap.get(this).winding;}
      set winding(value){const next=String(value);if(next!=='evenOdd'&&next!=='nonZero'){const err=new RangeError(`GraphicsPath.winding must be 'evenOdd' or 'nonZero'; got '${next}'.`);err.name='ArgumentError';throw err;}pathMap.get(this).winding=next;}
      moveTo(x,y){this.#ensure();this.commands.push(1);this.data.push(Number(x),Number(y));}
      lineTo(x,y){this.#ensure();this.commands.push(2);this.data.push(Number(x),Number(y));}
      curveTo(controlX,controlY,anchorX,anchorY){this.#ensure();this.commands.push(3);this.data.push(Number(controlX),Number(controlY),Number(anchorX),Number(anchorY));}
      wideMoveTo(x,y){this.#ensure();this.commands.push(4);this.data.push(0,0,Number(x),Number(y));}
      wideLineTo(x,y){this.#ensure();this.commands.push(5);this.data.push(0,0,Number(x),Number(y));}
      cubicCurveTo(cx1,cy1,cx2,cy2,ax,ay){this.#ensure();this.commands.push(6);this.data.push(Number(cx1),Number(cy1),Number(cx2),Number(cy2),Number(ax),Number(ay));}
      #ensure(){
        if(this.commands===null||this.commands===undefined)this.commands=graphicsVectors.intVector([]);
        if(this.data===null||this.data===undefined)this.data=graphicsVectors.numberVector([]);
      }
    }
    finalizeGraphicsType(GraphicsPath,v=>pathMap.has(v));
    class GraphicsTrianglePath {
      constructor(vertices=null,indices=null,uvtData=null,culling='none'){
        if(new.target!==GraphicsTrianglePath)throw new TypeError('GraphicsTrianglePath is final and cannot be subclassed.');
        triPathMap.set(this,{culling:'none'});
        this.vertices=vertices;this.indices=indices;this.uvtData=uvtData;this.culling=culling;
        return Object.seal(this);
      }
      get culling(){return triPathMap.get(this).culling;}
      set culling(value){const next=String(value);if(!['none','positive','negative'].includes(next)){const err=new RangeError(`GraphicsTrianglePath.culling is invalid: '${next}'.`);err.name='ArgumentError';throw err;}triPathMap.get(this).culling=next;}
    }
    finalizeGraphicsType(GraphicsTrianglePath,v=>triPathMap.has(v));
    function makeGraphicsInterface(name,check){
      const Iface=function(){throw new TypeError(`${name} is an interface and cannot be instantiated.`);};
      Object.defineProperty(Iface,'name',{value:name});
      Iface.__nfIs=check;
      Object.defineProperty(Iface,Symbol.hasInstance,{value:check});
      return Iface;
    }
    const IGraphicsFill=makeGraphicsInterface('IGraphicsFill',v=>GraphicsSolidFill.__nfIs(v)||GraphicsGradientFill.__nfIs(v)||GraphicsBitmapFill.__nfIs(v)||GraphicsEndFill.__nfIs(v)||Boolean(getFte3D()?.GraphicsShaderFill?.__nfIs(v)));
    const IGraphicsPath=makeGraphicsInterface('IGraphicsPath',v=>GraphicsPath.__nfIs(v)||GraphicsTrianglePath.__nfIs(v));
    const IGraphicsStroke=makeGraphicsInterface('IGraphicsStroke',v=>GraphicsStroke.__nfIs(v));
    const IGraphicsData=makeGraphicsInterface('IGraphicsData',v=>IGraphicsFill.__nfIs(v)||IGraphicsPath.__nfIs(v)||IGraphicsStroke.__nfIs(v));
    const IBitmapDrawable=makeGraphicsInterface('IBitmapDrawable',v=>Boolean(builtins['flash.display.DisplayObject']?.__nfIs(v)||getBitmap()?.BitmapData?.__nfIs(v)));
    const builtins={
      'flash.display.Graphics':Graphics,
      'flash.display.IBitmapDrawable':IBitmapDrawable,
      'flash.display.IGraphicsData':IGraphicsData,
      'flash.display.IGraphicsFill':IGraphicsFill,
      'flash.display.IGraphicsPath':IGraphicsPath,
      'flash.display.IGraphicsStroke':IGraphicsStroke,
      'flash.display.GraphicsSolidFill':GraphicsSolidFill,
      'flash.display.GraphicsGradientFill':GraphicsGradientFill,
      'flash.display.GraphicsBitmapFill':GraphicsBitmapFill,
      'flash.display.GraphicsEndFill':GraphicsEndFill,
      'flash.display.GraphicsStroke':GraphicsStroke,
      'flash.display.GraphicsPath':GraphicsPath,
      'flash.display.GraphicsTrianglePath':GraphicsTrianglePath,
      'flash.geom.Point':Point,'flash.geom.Rectangle':Rectangle,'flash.geom.Matrix':Matrix,'flash.geom.ColorTransform':ColorTransform,'flash.geom.Transform':Transform
    };
    for(const[name,type]of Object.entries(graphicsEnums))builtins['flash.display.'+name]=type;
    for(const[name,owners]of Object.entries({DisplayObject:null,InteractiveObject:interactiveOwners,DisplayObjectContainer:containerOwners,MovieClip:['movie_clip'],SimpleButton:['button'],Sprite:spriteOwners,Shape:['shape'],Bitmap:['bitmap'],TextField:['text'],StaticText:['text']})) {
      const allocation={Sprite:'sprite',Shape:'shape',MovieClip:'movie_clip',Bitmap:'bitmap',TextField:'text_field',SimpleButton:'button'}[name];
      function allocate(){
        if(name==='StaticText'){const err=new RangeError('Error #2012: StaticText$ class cannot be instantiated.');err.name='ArgumentError';err.errorID=2012;throw err;}
        if(name==='DisplayObject'||name==='InteractiveObject'||name==='DisplayObjectContainer')throw new TypeError(`ArgumentError: Error #2012: ${name}$ class cannot be instantiated.`);
        if(!graph||!allocation)throw new TypeError(`Dynamic new ${name}() is not supported. Use an authored instance for this owner.`);
        return createDynamic(allocation);
      }
      function NativeDisplay(...args){if(name==='Bitmap'){bitmapArguments(args);const receiver=allocate();initializeBitmap(receiver,args);return receiver;}if(name==='SimpleButton'){simpleButtonArguments(args);const receiver=allocate();initializeSimpleButton(receiver,args);return receiver;}if(name==='StaticText')return allocate();if(args.length)throw new TypeError(`${name} construction requires no arguments.`);return allocate();}
      if((allocation||name==='SimpleButton')&&graph){
        NativeDisplay.__nfAllocate=({className}={})=>{
          const symbol=project?.symbols.find(symbol=>symbol.linkage_id&&symbol.class_name===className);
          if(!symbol)return allocate();
          const linkedRef=JSON.parse(player.create_linked(symbol.linkage_id));
          snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
          const receiver=proxyForRef(linkedRef);
          prepareLinked(receiver,true);return receiver;
        };
        NativeDisplay.__nfDiscardProvisional=receiver=>{
          if(!receiver||typeof player.discard_provisional_display!=='function')return false;
          const ref=referenceOf(receiver);
          if(!ref?.key)return false;
          const discarded=Boolean(player.discard_provisional_display(ref.key));
          if(discarded){
            snapshotCache=null;nodesCache=null;childMapCache=null;player.__nfRawSnapshot=null;
            onDiscardProvisional?.(receiver,ref);
          }
          return discarded;
        };
      }
      NativeDisplay.__nfIs=value=>{
        if(value&&value===getStage())return ['DisplayObject','InteractiveObject','DisplayObjectContainer'].includes(name);
        try{
          if(!alive(value))return false;
          const {owner,staticText}=ownerInfo(value);
          if(name==='StaticText')return staticText;
          if((name==='InteractiveObject'||name==='TextField')&&staticText)return false;
          return owners===null||owners.includes(owner);
        }catch(_){return false;}
      };
      NativeDisplay.__nfInitialize=(receiver,args)=>{if(name==='Bitmap'){if(!NativeDisplay.__nfIs(receiver))throw new TypeError('Bitmap base initialization requires a Bitmap display object.');initializeBitmap(receiver,args);onSuperConstruct?.(receiver);return;}if(name==='SimpleButton'){if(!NativeDisplay.__nfIs(receiver))throw new TypeError('SimpleButton base initialization requires a SimpleButton display object.');initializeSimpleButton(receiver,args);onSuperConstruct?.(receiver);return;}if(args.length||!NativeDisplay.__nfIs(receiver))throw new TypeError(`${name} base initialization requires an existing compatible display instance and no arguments.`);if(name==='MovieClip')refreshLegacyCallbacks(receiver);onSuperConstruct?.(receiver);};
      Object.defineProperty(NativeDisplay,Symbol.hasInstance,{value:NativeDisplay.__nfIs});
      builtins[(name==='TextField'||name==='StaticText'?'flash.text.':'flash.display.')+name]=NativeDisplay;
    }
    builtins['flash.text.TextField'].isFontCompatible=(fontName,fontStyle)=>{
      const text=getText();
      if(!text?.isFontCompatible)throw new Error('TextField.isFontCompatible requires the shared text service.');
      return text.isFontCompatible(fontName,fontStyle);
    };
    function needsCustomDrawSnapshot(source){
      if(!graph||!alive(source)||extMasks.size===0)return false;
      const full=snapshot();
      return Boolean(full?.objects?.__byKey?.has(referenceOf(source)?.key));
    }
    function buildDrawSnapshot(source,m,ct){
      const full=snapshot(),list=full.objects,srcNode=descriptor(source,list);
      const invWorld=inverse(srcNode.world),affine=multiply(m,invWorld);
      const subKeys=new Set();
      for(const n of list)if(descendant(n,srcNode,list))subKeys.add(nodeKey(n));
      const composeRgba=rgba=>{
        if(!rgba)return rgba;
        const clampB=v=>v<=0?0:v>=255?255:Math.round(v);
        return [
          clampB(rgba[0]*ct.multipliers[0]+ct.offsets[0]),
          clampB(rgba[1]*ct.multipliers[1]+ct.offsets[1]),
          clampB(rgba[2]*ct.multipliers[2]+ct.offsets[2]),
          clampB(rgba[3]*ct.multipliers[3]+ct.offsets[3]),
        ];
      };
      const composeCt=inner=>{
        const base=inner||identityColor;
        return {
          multipliers:[base.multipliers[0]*ct.multipliers[0],base.multipliers[1]*ct.multipliers[1],base.multipliers[2]*ct.multipliers[2],base.multipliers[3]*ct.multipliers[3]],
          offsets:[base.offsets[0]*ct.multipliers[0]+ct.offsets[0],base.offsets[1]*ct.multipliers[1]+ct.offsets[1],base.offsets[2]*ct.multipliers[2]+ct.offsets[2],base.offsets[3]*ct.multipliers[3]+ct.offsets[3]],
        };
      };
      const isIdentityCt=ct.multipliers.every(v=>v===1)&&ct.offsets.every(v=>v===0);
      const subGroups=(full.filter_groups||[]).filter(fg=>subKeys.has(refKey(fg.owner_ref)));
      const subGroupIds=new Set(subGroups.map(fg=>fg.id));
      const mappedGroups=subGroups.map(fg=>({
        ...fg,
        parent_id:fg.parent_id&&subGroupIds.has(fg.parent_id)?fg.parent_id:null,
        opaque_background:fg.opaque_background&&!isIdentityCt?composeRgba(fg.opaque_background):fg.opaque_background,
      }));
      const neededClipIds=new Set();
      const collectClip=cid=>{
        if(!cid||neededClipIds.has(cid))return;
        neededClipIds.add(cid);
        const c=(full.clips||[]).find(item=>item.id===cid);
        if(c){
          for(const comp of [...(c.components||[]),...(c.alpha_components||[])]){
            for(const dep of (comp.clip_ids||[]))collectClip(dep);
          }
        }
      };
      const mappedDraws=(full.draws||[]).filter(d=>subKeys.has(refKey(d.owner_ref))).map(d=>{
        for(const cid of (d.clip_ids||[]))collectClip(cid);
        let kind=d.kind?.type==='painted_path'?{...d.kind,type:'gradient_path'}:d.kind;
        let alpha=d.alpha;
        if(!isIdentityCt){
          if(kind.type==='rectangle'||kind.type==='ellipse'||kind.type==='path'||kind.type==='gradient_path'){
            kind={...kind,fill:composeRgba(kind.fill),stroke:composeRgba(kind.stroke)};
            if(kind.fill_gradient)kind.fill_gradient={...kind.fill_gradient,stops:kind.fill_gradient.stops.map(s=>({...s,color:composeRgba(s.color)}))};
          }else if(kind.type==='bitmap_pixels'){
            kind={...kind,color_transform:composeCt(kind.color_transform)};
          }else if(kind.type==='text'){
            kind={...kind,color:composeRgba(kind.color)};
          }else if(kind.type==='text_field'){
            alpha=Math.max(0,Math.min(1,(d.alpha*ct.multipliers[3])+(ct.offsets[3]/255)));
          }
        }
        return {
          ...d,
          transform:multiply(affine,d.transform),
          alpha,
          filter_id:d.filter_id&&subGroupIds.has(d.filter_id)?d.filter_id:null,
          kind,
        };
      });
      for(const fg of mappedGroups){
        for(const cid of (fg.clip_ids||[]))collectClip(cid);
      }
      const mapComp=comp=>({...comp,matrix:multiply(affine,comp.matrix)});
      const mappedClips=(full.clips||[]).filter(c=>neededClipIds.has(c.id)).map(c=>({
        ...c,
        components:(c.components||[]).map(mapComp),
        ...(c.alpha_components?{alpha_components:c.alpha_components.map(mapComp)}:{}),
      }));
      return {objects:[],semantics:[],clips:mappedClips,filter_groups:mappedGroups,draws:mappedDraws};
    }
    return {methods,get,set,builtins,hasAccessibilityImplementations:()=>hasCustomAccessibility,stageContainer,setGraphicsVectorFactories,setSecuritySandbox,isObjectInaccessible:target=>{if(!target||target===getStage()||!alive(target))return false;const list=nodes();return isNodeInaccessible(descriptor(target,list),list);},as2Ref,readAccProps:target=>accProps.get(target),as2GlobalPropRef,toggleHighQuality,showRedrawRegions,as2RedrawRegions,as2CanFocus,as2Tab,as2FocusBounds,lifecycle:(type,target)=>{if(type==='removed_from_stage')callLegacy(target,'onUnload');},targetPath,resolveTarget,descriptor,ownerOf,ownerInfo,childByName,hasChild,snapshot,enrichSnapshot,needsCustomDrawSnapshot,buildDrawSnapshot,nodes,alive,referenceAlive,convert,bounds,parentSpace,children,nodeProxy,addLegacyEvent,rebindLegacyEvents,flushClipLoads,notifyData,setLegacyCallback,refreshLegacyCallbacks,enterFrame,press,pointer,cancelPointer,updateDrag,hasDrag:()=>Boolean(dragging),pick,pickDetails,inputRoute,resolveInput,handCursor,prune,clear:()=>{snapshotCache=null;nodesCache=null;childMapCache=null;as2SettingsCache=null;extMasks.clear();explicitBitmapCache.clear();ownerCache.clear();descriptorCache.clear();legacy.clear();pendingClipLoads.length=0;staticTextLifetimes.clear();accProps=new WeakMap();spriteSoundTransforms=new WeakMap();securitySandboxes=new WeakMap();touchDragId=null;contextMenus=new WeakMap();accessImpls=new WeakMap();buttonRecords=new WeakMap();softKeyboardNeeds=new WeakMap();softKeyboardRects=new WeakMap();transformMatrix3D=new WeakMap();transformPerspective=new WeakMap();as2TabActive=false;cancelPointer();},UNHANDLED};
  }
  const api={create,...graphicsEnums,normalizedRotation,UNHANDLED};
  if(typeof module!=='undefined'&&module.exports)module.exports=api;else global.NeoFlashDisplay=api;
})(globalThis);
