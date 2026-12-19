/* Publication-owned, complete-file Sound playback over Web Audio.
 * Original implementation; primary API contracts:
 * https://airsdk.dev/reference/actionscript/3.0/flash/media/Sound.html
 * https://airsdk.dev/reference/actionscript/3.0/flash/media/SoundChannel.html
 * https://airsdk.dev/reference/actionscript/3.0/flash/media/SoundTransform.html
 * https://open-flash.github.io/mirrors/as2-language-reference/Sound.html
 * Loading reuses URLLoader's portable resources/HTTP/CORS policy. MP3 and WAV
 * preflight reserves PCM before browser decoding; browser codec support still
 * determines success. AS2 metadata/channel matrices use the shared Rust core.
 * No streaming, AS3 ID3, sampleData/extract, AS3 channel matrix or
 * MovieClip sound hierarchy is implied. AS2 stop and transforms apply to this
 * adapter's own channels, not a document-wide mixer.
 * Timeline (frame) sounds: the Rust Player decides which sound starts, stops or
 * seeks and at which offset (SoundCommand); `timeline()` only decodes each
 * embedded resource once and schedules Web Audio sources on the shared bus.
 */
(function(global){
  'use strict';
  const fail=name=>{throw new TypeError(`${name} is not supported by the complete-file audio profile.`);};
  function message(error){try{if(typeof error?.message==='string')return error.message;return String(error);}catch(_){return '<unprintable audio error>';}}
  function number(value,name,min,max){if(typeof value!=='number'||!Number.isFinite(value)||value<min||value>max)throw new RangeError(`${name} requires a finite number from ${min} through ${max}.`);return value;}
  function create(options={}){
    const {events=global.NeoFlashEvents,net,binary,player,wasm}=options;
    const formats=options.formats||global.NeoFlashAudioFormats||(typeof module!=='undefined'&&module.exports?require('./audio-formats.js'):null);
    if(!events?.create||!net?.URLLoader||!binary?.toBytes||!formats?.inspect)throw new TypeError('Sound requires the shared Event, resource, ByteArray and audio-format services.');
    const maxDecodedBytes=options.maxDecodedBytes??128*1024*1024,maxChannels=options.maxChannels??32,maxSounds=options.maxSounds??256;
    if(!Number.isSafeInteger(maxDecodedBytes)||maxDecodedBytes<1||maxDecodedBytes>128*1024*1024||!Number.isInteger(maxChannels)||maxChannels<1||maxChannels>32||!Number.isInteger(maxSounds)||maxSounds<1||maxSounds>256)throw new RangeError('Audio budgets exceed the supported 128 MiB PCM, 32 channels and 256 Sound objects.');
    const sounds=new WeakMap(),channels=new WeakMap(),transforms=new WeakMap(),legacy=new WeakMap(),targetStates=new WeakMap(),id3Infos=new WeakSet(),loaderContexts=new WeakMap();
    const soundSlots=new Set(),playing=new Set(),decodes=new Set(),mixerSubscribers=new Set();
    let legacyVolume=100;
    let generation=1,disposed=false,resetting=false,context=null,master=null,unlocked=false,muted=false,resuming=null,decodedBytes=0,used=false,lastError='',mixerBufferTime=0,mixerTransform={volume:1,pan:0,leftToLeft:1,leftToRight:0,rightToLeft:0,rightToRight:1};
    // AS2 scripts often overwrite a Sound after each click. Keep pending loads
    // and playing channels alive, but let the script decide how long an idle
    // Sound lives. A slot retains only the accounting needed after collection.
    // Hosts without WeakRef keep the original bounded, strong registry.
    function liveSound(slot){
      if(!slot.ref)return slot;
      const sound=slot.loading||slot.ref.deref();
      if(!sound&&soundSlots.delete(slot)){
        slot.owners?.delete(slot);
        if(slot.attachment)releaseAttachment(slot.attachment);
        else decodedBytes-=slot.bytes;
      }
      return sound;
    }
    function sweepSounds(){for(const slot of soundSlots)liveSound(slot);}
    const soundRecords={
      add(sound){soundSlots.add(sound);},
      trackLegacy(sound){
        if(typeof WeakRef!=='function')return;
        const slot={ref:new WeakRef(sound),bytes:0};
        soundSlots.delete(sound);soundSlots.add(slot);sound.legacyOwner.slot=slot;
      },
      delete(sound){
        const slot=sound.legacyOwner?.slot;
        slot?.owners?.delete(slot);
        soundSlots.delete(slot||sound);
      },
      clear(){
        for(const slot of soundSlots)if(slot.ref){slot.owners?.delete(slot);slot.attachment=null;slot.loading=null;}
        soundSlots.clear();
      },
      get size(){if(soundSlots.size>=maxSounds)sweepSounds();return soundSlots.size;},
      *[Symbol.iterator](){for(const slot of soundSlots){const sound=liveSound(slot);if(sound)yield sound;}},
    };
    function syncLegacySlot(sound){
      const slot=sound.legacyOwner?.slot;
      if(slot){
        slot.loading=sound.load?sound:null;
        slot.attachment=sound.attachment;
        slot.bytes=sound.bytes;
      }
    }
    function setLoad(sound,token){sound.load=token;syncLegacySlot(sound);}
    class ID3Info {
      constructor(){
        this.album=null;this.artist=null;this.comment=null;this.genre=null;this.songName=null;this.track=null;this.year=null;
        id3Infos.add(this);
      }
    }
    function createId3Info(data=null){
      const info=new ID3Info();
      if(data){
        info.album=data.album??null;info.artist=data.artist??null;info.comment=data.comment??null;
        info.genre=data.genre??null;info.songName=data.songName??null;info.track=data.track??null;info.year=data.year??null;
      }
      return info;
    }
    class SoundLoaderContext {
      constructor(bufferTime=1000,checkPolicyFile=false){
        loaderContexts.set(this,{bufferTime:Number(bufferTime),checkPolicyFile:Boolean(checkPolicyFile)});
      }
      get bufferTime(){const r=loaderContexts.get(this);if(!r)throw new TypeError('Expected SoundLoaderContext.');return r.bufferTime;}
      set bufferTime(value){const r=loaderContexts.get(this);if(!r)throw new TypeError('Expected SoundLoaderContext.');r.bufferTime=Number(value);}
      get checkPolicyFile(){const r=loaderContexts.get(this);if(!r)throw new TypeError('Expected SoundLoaderContext.');return r.checkPolicyFile;}
      set checkPolicyFile(value){const r=loaderContexts.get(this);if(!r)throw new TypeError('Expected SoundLoaderContext.');r.checkPolicyFile=Boolean(value);}
    }
    const isUserGesture=options.isUserGesture||(()=>{const ua=global.navigator?.userActivation;return ua?ua.isActive===true:true;});
    function open(){if(disposed)throw new Error('This audio service has been disposed.');if(resetting)throw new Error('This audio service is resetting. Retry after Restart.');}
    function state(value,table){open();const record=table.get(value);if(!record)throw new TypeError('Expected an audio object from this publication.');if(record.generation!==generation)throw new Error('This audio object belongs to a previous publication session.');return record;}
    const hub=events.create({weakTargets:true,alive:target=>!disposed&&(sounds.get(target)||channels.get(target))?.generation===generation});
    function status(){
      let loading=0,loaded=0,pending=0,active=0;
      for(const record of soundRecords){if(record.load)loading++;if(record.buffer)loaded++;}
      for(const record of playing){if(record.started)active++;else pending++;}
      for(const voice of voices){if(voice.source)active++;else pending++;}
      pending+=blockedEvents;
      return {state:!used?'idle':lastError?'error':pending&&(!unlocked||context?.state!=='running')?'awaiting_gesture':muted?'muted':active?'running':loading?'loading':'ready',pending,active,loading,loaded,muted,unlocked,decodedBytes,error:lastError};
    }
    function changed(){options.onState?.(status());}
    function cleanupAll(operations){
      const errors=[];
      for(const operation of operations)try{operation();}catch(error){errors.push(error);}
      if(errors.length===1)throw errors[0];
      if(errors.length)throw new AggregateError(errors,'Audio cleanup failed.',{cause:errors[0]});
    }
    function report(error){lastError=message(error);changed();if(options.onError)options.onError(error);else throw error;}
    function emit(receiver,event){
      const epoch=generation;hub.dispatch(receiver,event);
      if(!disposed&&generation===epoch)options.afterEvent?.();
      return !disposed&&generation===epoch;
    }
    function ensureContext(){
      open();if(context)return context;
      const Ctor=global.AudioContext||global.webkitAudioContext;
      if(!options.createContext&&!Ctor)throw new Error('This browser does not provide Web Audio.');
      const next=options.createContext?options.createContext():new Ctor();
      if(!next||typeof next.decodeAudioData!=='function'||typeof next.createStereoPanner!=='function')throw new Error('Sound requires AudioContext decoding, gain and stereo panning support.');
      context=next;master=context.createGain();master.gain.value=0;master.connect(context.destination);return context;
    }
    // An untargeted AS2 Sound controls the whole movie. Keep this level
    // separate from both MovieClip transforms and the host's mute switch.
    function updateMaster(){
      if(master)master.gain.value=unlocked&&!muted?legacyVolume/100:0;
    }
    function sourceGain(record,volume){
      // An explicitly silent untargeted source must also connect at zero.
      // Fractional volume is applied only once, by the master.
      return legacyVolume===0&&record.sound.legacyOwner?.target===null?0:volume;
    }
    function applyOpaqueVolume(el,volume){
      const gain=Math.max(0,Math.min(1,volume*legacyVolume/100));
      el.muted=!unlocked||muted||gain===0;el.volume=gain;
    }
    function panGains(volume,pan){
      return {
        leftToLeft:pan<=0?volume:volume*(1-pan),
        leftToRight:0,
        rightToLeft:0,
        rightToRight:pan>=0?volume:volume*(1+pan),
      };
    }
    class SoundTransform {
      constructor(volume=1,pan=0){
        const v=number(volume,'SoundTransform.volume',0,1),p=number(pan,'SoundTransform.pan',-1,1);
        transforms.set(this,{volume:v,pan:p,...panGains(v,p)});Object.seal(this);
      }
      get volume(){return transform(this).volume;}
      set volume(value){const r=transform(this);r.volume=number(value,'SoundTransform.volume',0,1);Object.assign(r,panGains(r.volume,r.pan));}
      get pan(){return transform(this).pan;}
      set pan(value){const r=transform(this);r.pan=number(value,'SoundTransform.pan',-1,1);Object.assign(r,panGains(r.volume,r.pan));}
    }
    function transform(value){const record=transforms.get(value);if(!record)throw new TypeError('Expected SoundTransform.');return record;}
    function transformCopy(value){const r=transform(value);return {volume:r.volume,pan:r.pan,leftToLeft:r.leftToLeft,leftToRight:r.leftToRight,rightToLeft:r.rightToLeft,rightToRight:r.rightToRight};}
    for(const name of ['leftToLeft','leftToRight','rightToLeft','rightToRight'])Object.defineProperty(SoundTransform.prototype,name,{
      get(){return transform(this)[name];},
      set(value){
        const r=transform(this);
        r[name]=number(value,'SoundTransform.'+name,0,1);
        const leftOut=r.leftToLeft+r.rightToLeft,rightOut=r.leftToRight+r.rightToRight;
        r.volume=Math.max(0,Math.min(1,Math.max(leftOut,rightOut)));
        if(r.leftToRight===0&&r.rightToLeft===0&&r.volume>0)r.pan=Math.max(-1,Math.min(1,(r.rightToRight-r.leftToLeft)/r.volume));
        else r.pan=0;
      }
    });
    function matMul(a,b){
      return [
        a[0]*b[0]+a[2]*b[1],
        a[1]*b[0]+a[3]*b[1],
        a[0]*b[2]+a[2]*b[3],
        a[1]*b[2]+a[3]*b[3],
      ];
    }
    function computeTransformPlan(channelTf,targetTf=null,mixerTf=mixerTransform){
      if(typeof wasm?.as3_sound_transform_plan_json==='function'){
        const res=JSON.parse(wasm.as3_sound_transform_plan_json(JSON.stringify(channelTf),targetTf?JSON.stringify(targetTf):'',mixerTf?JSON.stringify(mixerTf):''));
        res.is_matrix=Boolean(res.isMatrix??res.is_matrix);
        return res;
      }
      const ch=channelTf||{volume:1,pan:0,leftToLeft:1,leftToRight:0,rightToLeft:0,rightToRight:1};
      let m=[ch.leftToLeft,ch.rightToLeft,ch.leftToRight,ch.rightToRight];
      for(const next of [targetTf,mixerTf]){
        if(next)m=matMul(m,[next.leftToLeft,next.rightToLeft,next.leftToRight,next.rightToRight]);
      }
      const gains=m.map(v=>Math.max(0,Math.min(10,Number(v)||0)));
      const [ll,rl,lr,rr]=gains;
      const outVol=Math.max(ll,rr);
      const isPurePan=Math.abs(rl)<=1e-6&&Math.abs(lr)<=1e-6&&(outVol<=1e-6||Math.abs(ll-outVol)<=1e-5||Math.abs(rr-outVol)<=1e-5);
      if(isPurePan&&outVol<=1+1e-6){
        const pan=outVol<=1e-6?0:(Math.abs(ll-rr)<=1e-6?0:(ll>=rr?-(1-rr/outVol):(1-ll/outVol)));
        return {is_matrix:false,volume:Math.max(0,Math.min(1,outVol)),pan:Math.max(-1,Math.min(1,pan)),gains};
      }
      return {is_matrix:true,volume:Math.max(0,Math.min(1,Math.max(ll+rl,lr+rr))),pan:0,gains};
    }
    Object.defineProperties(SoundTransform,{
      __nfToWire:{value:value=>transformCopy(value)},
      __nfFromWire:{value(wire){
        const st=new SoundTransform(Math.max(0,Math.min(1,Number(wire?.volume??1))),Math.max(-1,Math.min(1,Number(wire?.pan||0))));
        const rec=transforms.get(st);
        if(wire&&typeof wire==='object'){
          for(const k of ['leftToLeft','leftToRight','rightToLeft','rightToRight'])if(typeof wire[k]==='number'&&Number.isFinite(wire[k]))rec[k]=Math.max(0,Math.min(1,wire[k]));
        }
        return st;
      }},
      __nfPlan:{value:(ch,target=null,includeMixer=true)=>({...computeTransformPlan(ch,target,includeMixer?mixerTransform:null),movieGain:legacyVolume/100})},
      __nfStreamBus:{value(){
        if(disposed)return null;
        try{
          const ctx=ensureContext();
          return {context:ctx,destination:master,unlocked,muted,generation,resume:()=>{
            used=true;
            return !muted&&(!unlocked||ctx.state!=='running')&&isUserGesture()?resumeFromGesture():Promise.resolve(unlocked);
          }};
        }catch(_){return null;}
      }},
      __nfSubscribeMixer:{value(fn){if(typeof fn!=='function')return ()=>{};mixerSubscribers.add(fn);return ()=>mixerSubscribers.delete(fn);}},
    });
    function position(record){
      if(!record.started)return record.position;
      if(record.mediaElement)return (Number(record.mediaElement.currentTime)||0)*1000;
      const elapsed=Math.max(0,context.currentTime-record.startedAt),segment=record.sound.buffer.duration-record.offset;
      return elapsed>=record.duration?record.sound.buffer.duration*1000:(record.offset+(segment?elapsed%segment:0))*1000;
    }
    function disconnect(record){
      if(record.mediaElement){
        for(const [t,fn] of record.mediaListeners||[])try{record.mediaElement.removeEventListener(t,fn);}catch(_){}
        try{record.mediaElement.pause();record.mediaElement.muted=true;record.mediaElement.removeAttribute('src');record.mediaElement.load?.();}catch(_){}
        record.mediaElement=null;record.mediaListeners=null;
      }
      for(const node of [record.source,record.gain,record.panner,...(record.matrixNodes||[])])try{node?.disconnect();}catch(_){}
      record.source=record.gain=record.panner=null;record.matrixNodes=null;record.matrixGains=null;
    }
    function stop(record){
      if(record.stopped)return;record.stopped=true;playing.delete(record);
      record.sound.legacyOwner?.owned.delete(record.receiver);
      cleanupAll([
        ()=>{record.position=position(record);},
        ()=>{const source=record.source;record.started=false;if(source){source.onended=null;try{source.stop();}catch(_){}}},
        ()=>disconnect(record),changed,
      ]);
    }
    function completed(record,source){
      if(disposed||record.generation!==generation||record.stopped||(source&&record.source!==source))return;
      const dur=record.sound.buffer?record.sound.buffer.duration:(record.sound.opaqueDuration||0);
      record.position=dur*1000;record.started=false;record.stopped=true;playing.delete(record);
      if(source)source.onended=null;
      record.sound.legacyOwner?.owned.delete(record.receiver);
      disconnect(record);changed();
      try{emit(record.receiver,new events.Event('soundComplete'));}catch(error){if(!disposed&&record.generation===generation)report(error);}
    }
    function connectMatrix(record,gain,result){
      if(typeof context.createChannelSplitter!=='function'||typeof context.createChannelMerger!=='function')throw new Error('SoundTransform channel matrix requires Web Audio channel splitter/merger support.');
      for(const node of record.matrixNodes||[])try{node.disconnect();}catch(_){}
      const splitter=context.createChannelSplitter(2),merger=context.createChannelMerger(2),gains=result.gains.map(value=>{const node=context.createGain();node.gain.value=value;return node;});
      // Only graph wiring lives here; Rust computes all matrix coefficients.
      // Web Audio duplicates mono into two logical inputs before the matrix.
      gain.disconnect();record.panner?.disconnect();record.panner=null;
      gain.gain.value=sourceGain(record,1);gain.channelCount=2;gain.channelCountMode='explicit';gain.channelInterpretation='speakers';gain.connect(splitter);
      for(const [i,input,output] of [[0,0,0],[1,1,0],[2,0,1],[3,1,1]]){splitter.connect(gains[i],input);gains[i].connect(merger,0,output);}
      merger.connect(master);record.matrixNodes=[splitter,merger,...gains];record.matrixGains=gains;
    }
    function applyLiveChannelTransform(record){
      if(!record.started)return;
      if(record.mediaElement){
        const plan=computeTransformPlan(record.transform,record.targetTransform,mixerTransform);
        applyOpaqueVolume(record.mediaElement,plan.volume);
        return;
      }
      if(!record.gain||!context)return;
      if(record.matrixGains)record.gain.gain.value=sourceGain(record,1);
      if(record.matrix){
        const scaledGains=matMul(record.matrix.gains,[mixerTransform.leftToLeft,mixerTransform.rightToLeft,mixerTransform.leftToRight,mixerTransform.rightToRight]);
        if(!record.matrixGains)connectMatrix(record,record.gain,{gains:scaledGains});
        else for(let i=0;i<4;i++)record.matrixGains[i].gain.value=scaledGains[i];
        return;
      }
      const plan=computeTransformPlan(record.transform,record.targetTransform,mixerTransform);
      const canMatrix=typeof context.createChannelSplitter==='function'&&typeof context.createChannelMerger==='function';
      if(plan.is_matrix&&canMatrix){
        if(!record.matrixGains)connectMatrix(record,record.gain,plan);
        else for(let i=0;i<4;i++)record.matrixGains[i].gain.value=plan.gains[i];
      }else{
        if(record.matrixNodes){
          for(const node of record.matrixNodes)try{node.disconnect();}catch(_){}
          record.matrixNodes=null;record.matrixGains=null;
          record.gain.disconnect();
          record.panner=context.createStereoPanner();
          record.gain.gain.value=sourceGain(record,plan.volume);
          record.panner.pan.value=plan.pan;
          record.gain.connect(record.panner);
          record.panner.connect(master);
        }else{
          record.gain.gain.value=sourceGain(record,plan.volume);
          if(record.panner)record.panner.pan.value=plan.pan;
        }
      }
    }
    function makeAudioElement(){return options.createAudio?options.createAudio():(typeof global.document?.createElement==='function'?global.document.createElement('audio'):null);}
    function startOpaqueChannel(record){
      if(record.stopped||record.started||!record.sound.opaqueAudioUrl||!unlocked)return;
      const dur=record.sound.opaqueDuration||0;
      if(dur>0&&record.offset>dur){stop(record);throw new RangeError('Sound startTime is beyond the decoded duration.');}
      const el=makeAudioElement();
      if(!el)return;
      const plan=computeTransformPlan(record.transform,record.targetTransform,mixerTransform);
      applyOpaqueVolume(el,plan.volume);
      el.preload='auto';
      let loopsLeft=record.loops;
      const listeners=[];
      const onEnded=()=>{
        if(disposed||record.generation!==generation||record.stopped||record.mediaElement!==el)return;
        if(loopsLeft>0){
          loopsLeft--;
          try{el.currentTime=record.offset;Promise.resolve(el.play()).catch(()=>{});}catch(_){}
          return;
        }
        completed(record,null);
      };
      el.addEventListener('ended',onEnded);listeners.push(['ended',onEnded]);
      el.src=record.sound.opaqueAudioUrl;
      if(record.offset>0){try{el.currentTime=record.offset;}catch(_){}}
      record.mediaElement=el;record.mediaListeners=listeners;record.started=true;
      try{Promise.resolve(el.play()).catch(()=>{});}catch(error){stop(record);throw error;}
    }
    function startChannel(record){
      if(record.stopped||record.started)return;
      if(record.sound.opaqueAudioUrl&&!record.sound.buffer){startOpaqueChannel(record);return;}
      if(!record.sound.buffer||!unlocked||context?.state!=='running')return;
      const buffer=record.sound.buffer;
      if(record.offset>buffer.duration){stop(record);throw new RangeError('Sound startTime is beyond the decoded duration.');}
      const plan=record.matrix?null:computeTransformPlan(record.transform,record.targetTransform,mixerTransform);
      const canMatrix=typeof context.createChannelSplitter==='function'&&typeof context.createChannelMerger==='function';
      const useMatrix=Boolean(record.matrix||(plan?.is_matrix&&canMatrix));
      const source=context.createBufferSource(),gain=context.createGain(),panner=useMatrix?null:context.createStereoPanner();
      gain.gain.value=sourceGain(record,useMatrix?1:plan.volume);if(panner)panner.pan.value=plan.pan;
      // Set every level before any source is connected. QA uses volume zero or
      // a permanently silent injected destination; no OS volume changes occur.
      if(useMatrix){
        const matrixResult=record.matrix?{gains:matMul(record.matrix.gains,[mixerTransform.leftToLeft,mixerTransform.rightToLeft,mixerTransform.leftToRight,mixerTransform.rightToRight])}:plan;
        connectMatrix(record,gain,matrixResult);
      }else{gain.connect(panner);panner.connect(master);}
      source.buffer=buffer;source.loop=record.loops>0;source.loopStart=record.offset;source.loopEnd=buffer.duration;source.connect(gain);
      record.source=source;record.gain=gain;record.panner=panner;record.startedAt=context.currentTime;record.started=true;record.duration=(buffer.duration-record.offset)*(record.loops+1);
      source.onended=()=>completed(record,source);
      try{source.start(record.startedAt,record.offset);source.stop(record.startedAt+record.duration);}
      catch(error){stop(record);throw error;}
    }
    function notifyMixerChanged(){
      for(const record of playing)applyLiveChannelTransform(record);
      for(const fn of mixerSubscribers){try{fn(mixerTransform);}catch(_){}}
    }
    function flush(){
      blockedEvents=0;flushVoices();
      const tNow=now();
      for(const record of [...playing]){
        if(disposed||record.generation!==generation)break;
        if(!record.started&&record.loops===0&&typeof record.createdAt==='number'&&tNow-record.createdAt>1.5){stop(record);continue;}
        startChannel(record);
      }
      notifyMixerChanged();changed();
    }
    function resumeFromGesture(){
      open();if(!isUserGesture())return Promise.reject(new Error('Audio needs an actual user gesture. Use Enable audio or an authored Play control.'));
      const ctx=ensureContext(),epoch=generation;used=true;lastError='';
      if(resuming)return resuming;
      resuming=Promise.resolve(typeof ctx.resume==='function'?ctx.resume():undefined).then(()=>{
        if(disposed||epoch!==generation||context!==ctx)return false;
        if(ctx.state!=='running')throw new Error('The browser has not enabled audio. Use the audio control again.');
        unlocked=true;muted=false;updateMaster();flush();return true;
      }).catch(error=>{if(disposed||epoch!==generation||context!==ctx)return false;throw error;}).finally(()=>{if(epoch===generation){resuming=null;changed();}});
      return resuming;
    }
    function unlockFromUserInput(){
      if(disposed||resetting||unlocked||muted||!used||!isUserGesture())return Promise.resolve(false);
      return resumeFromGesture().catch(()=>false);
    }
    // Private AS2 capture transport into the existing publication mute/output bus.
    function captureBus(){open();if(!isUserGesture())throw new Error('Microphone playback needs an actual user gesture.');const ctx=ensureContext();return {context:ctx,destination:master,ready:resumeFromGesture()};}
    function setMuted(value){open();if(typeof value!=='boolean')throw new TypeError('Audio mute requires a Boolean.');if(!value)return resumeFromGesture();muted=true;updateMaster();notifyMixerChanged();changed();return Promise.resolve(true);}
    function unpackCompressed(packed){
      const view=new DataView(packed.buffer,packed.byteOffset,packed.byteLength);
      const metaLen=view.getUint32(0,true);
      const meta=JSON.parse(new TextDecoder().decode(packed.subarray(4,4+metaLen)));
      return {meta,pcm:packed.slice(4+metaLen)};
    }
    function audioBufferToCanonicalPcm(buffer){
      if(!buffer||typeof buffer.getChannelData!=='function')return null;
      const inLen=buffer.length>>>0;
      if(inLen===0)return new Uint8Array(0);
      const inRate=Number(buffer.sampleRate)||44100;
      const c0=buffer.getChannelData(0),c1=buffer.numberOfChannels>1?buffer.getChannelData(1):c0;
      if(Math.abs(inRate-44100)<1e-3){
        const pcm=new Uint8Array(inLen*8),dv=new DataView(pcm.buffer);
        for(let i=0;i<inLen;i++){dv.setFloat32(i*8,c0[i]||0,true);dv.setFloat32(i*8+4,c1[i]||0,true);}
        return pcm;
      }
      const outLen=Math.max(1,Math.min(16*1024*1024,Math.round(inLen*(44100/inRate))));
      const pcm=new Uint8Array(outLen*8),dv=new DataView(pcm.buffer),ratio=inRate/44100;
      for(let i=0;i<outLen;i++){
        const srcPos=i*ratio,idx0=Math.min(inLen-1,Math.floor(srcPos)),idx1=Math.min(inLen-1,idx0+1),frac=srcPos-idx0;
        const l=(c0[idx0]||0)*(1-frac)+(c0[idx1]||0)*frac;
        const r=(c1[idx0]||0)*(1-frac)+(c1[idx1]||0)*frac;
        dv.setFloat32(i*8,l,true);
        dv.setFloat32(i*8+4,r,true);
      }
      return pcm;
    }
    function createPcmAudioBuffer(pcm,sampleCount,sampleRate=44100){
      const duration=sampleCount/sampleRate;
      const view=new DataView(pcm.buffer,pcm.byteOffset,pcm.byteLength);
      const ch0=new Float32Array(sampleCount),ch1=new Float32Array(sampleCount);
      for(let i=0;i<sampleCount;i++){
        ch0[i]=view.getFloat32(i*8,true);
        ch1[i]=view.getFloat32(i*8+4,true);
      }
      try{
        const ctx=ensureContext();
        if(typeof ctx?.createBuffer==='function'&&sampleCount>0){
          const buf=ctx.createBuffer(2,sampleCount,sampleRate);
          if(typeof buf.getChannelData==='function'){
            buf.getChannelData(0).set(ch0);
            if(buf.numberOfChannels>1)buf.getChannelData(1).set(ch1);
          }
          return buf;
        }
      }catch(_){}
      return {numberOfChannels:2,sampleRate,length:sampleCount,duration,getChannelData(ch){return ch===1?ch1:ch0;}};
    }
    class SoundChannel extends events.EventDispatcher {
      constructor(){super();fail('direct SoundChannel construction; use Sound.play()');}
      get position(){return position(state(this,channels));}
      get soundTransform(){const value=state(this,channels).transform,st=new SoundTransform(value.volume,value.pan);Object.assign(transforms.get(st),value);return st;}
      set soundTransform(value){const record=state(this,channels);record.transform=transformCopy(value);applyLiveChannelTransform(record);}
      stop(){stop(state(this,channels));}
      get leftPeak(){
        const r=state(this,channels),t=r.transform;
        if(r.stopped)return 0;
        if(!r.sound.inaccessible&&r.sound.pcmBytes&&typeof wasm?.as3_sound_channel_peaks_json==='function'){
          return JSON.parse(wasm.as3_sound_channel_peaks_json(r.sound.pcmBytes,position(r),JSON.stringify(t),JSON.stringify(mixerTransform))).leftPeak;
        }
        const plan=computeTransformPlan(t,r.targetTransform,mixerTransform);
        return Math.max(0,Math.min(1,plan.gains[0]+plan.gains[1]));
      }
      get rightPeak(){
        const r=state(this,channels),t=r.transform;
        if(r.stopped)return 0;
        if(!r.sound.inaccessible&&r.sound.pcmBytes&&typeof wasm?.as3_sound_channel_peaks_json==='function'){
          return JSON.parse(wasm.as3_sound_channel_peaks_json(r.sound.pcmBytes,position(r),JSON.stringify(t),JSON.stringify(mixerTransform))).rightPeak;
        }
        const plan=computeTransformPlan(t,r.targetTransform,mixerTransform);
        return Math.max(0,Math.min(1,plan.gains[2]+plan.gains[3]));
      }
    }
    function pumpSampleData(sound,startSample=0,maxIterations=8){
      const chunks=[];
      let samplePos=startSample,totalFrames=0;
      for(let iter=0;iter<maxIterations;iter++){
        if(!sound.receiver.hasEventListener('sampleData'))break;
        const ba=typeof binary?.ByteArray==='function'?new binary.ByteArray():null;
        if(!ba)break;
        let ev;
        if(typeof events?.SampleDataEvent==='function'){
          ev=new events.SampleDataEvent('sampleData',false,false,samplePos,ba);
        }else{
          ev=new events.Event('sampleData',false,false);
          ev.position=samplePos;
          ev.data=ba;
        }
        emit(sound.receiver,ev);
        const bytes=binary.toBytes(ev.data||ba);
        const frames=bytes.byteLength>>>3;
        if(frames<=0)break;
        chunks.push(bytes.slice(0,frames*8));
        samplePos+=frames;
        totalFrames+=frames;
        if(frames<2048)break;
      }
      if(totalFrames>0){
        const merged=new Uint8Array(totalFrames*8);
        let offset=0;
        for(const c of chunks){merged.set(c,offset);offset+=c.byteLength;}
        sound.pcmBytes=merged;
        sound.bytes=merged.byteLength;
        sound.buffer=createPcmAudioBuffer(merged,totalFrames,44100);
        return true;
      }
      return false;
    }
    function play(sound,startTime=0,loops=0,soundTransform=null,matrix=null,targetTransform=null){
      number(startTime,'Sound startTime',0,2147483647);if(!Number.isInteger(loops)||loops<0||loops>10000)throw new RangeError('Sound loops requires an integer from 0 through 10000.');
      const value=soundTransform===null?{volume:1,pan:0,leftToLeft:1,leftToRight:0,rightToLeft:0,rightToRight:1}:transformCopy(soundTransform);
      if(!sound.buffer&&!sound.opaqueAudioUrl&&!sound.load){
        if(sound.receiver?.hasEventListener?.('sampleData')){
          const startSample=Math.max(0,Math.round((startTime/1000)*44100));
          if(!pumpSampleData(sound,startSample)){
            sound.pcmBytes=new Uint8Array(0);
            sound.buffer=createPcmAudioBuffer(sound.pcmBytes,0,44100);
          }
        }else{
          throw new Error('Load a Sound before calling play().');
        }
      }
      const knownDur=sound.buffer?sound.buffer.duration:(sound.opaqueAudioUrl?sound.opaqueDuration:null);
      if(knownDur!==null&&knownDur>0&&startTime>knownDur*1000)throw new RangeError('Sound startTime is beyond the decoded duration.');
      if(playing.size>=maxChannels){
        let evicted=false;
        if(!unlocked){
          for(const old of playing){if(!old.started){stop(old);evicted=true;break;}}
        }
        if(!evicted&&playing.size>=maxChannels)throw new RangeError(`This publication supports at most ${maxChannels} active or pending sound channels.`);
      }
      ensureContext();used=true;
      const receiver=Object.create(SoundChannel.prototype),record={receiver,generation,sound,offset:startTime/1000,loops,transform:value,targetTransform,matrix,position:startTime,createdAt:now(),started:false,stopped:false,source:null,gain:null,panner:null,mediaElement:null,mediaListeners:null};
      channels.set(receiver,record);Object.assign(receiver,hub.methods(receiver));Object.seal(receiver);playing.add(record);
      startChannel(record);changed();
      if((!unlocked||context.state!=='running')&&isUserGesture())resumeFromGesture().catch(error=>{if(!disposed&&record.generation===generation)report(error);});
      return receiver;
    }
    function reserveDecode(token,bytes){
      if(bytes>maxDecodedBytes-decodedBytes)sweepSounds();
      if(!Number.isSafeInteger(bytes)||bytes<1||bytes>maxDecodedBytes-decodedBytes)throw new RangeError('Decoded audio would exceed the publication PCM budget.');
      token.reserved=bytes;decodedBytes+=bytes;decodes.add(token);
    }
    function releaseReservation(token){if(token.reserved){decodedBytes-=token.reserved;token.reserved=0;}}
    // Only the original publication's embedded audio can share a decode. A
    // scoped child can shadow the same URL, so verify the bytes URLLoader
    // actually returned before sharing. Neither URL loads nor mounted assets
    // add keys to this table.
    const embeddedAudio=new Map((options.resources||[]).filter(r=>r.data_base64&&r.media_type?.startsWith('audio/')).map(r=>[r.path,r.data_base64]));
    const attachments=new Map();
    function embeddedPath(token,bytes){
      const owner=token.sound.legacyOwner;
      if(!owner||owner.attachedId===null||token.http||token.sound.inaccessible)return null;
      const path=token.sound.url,encoded=embeddedAudio.get(path);
      if(!encoded||encoded.length!==Math.ceil(bytes.byteLength/3)*4)return null;
      const original=global.atob(encoded);
      if(original.length!==bytes.byteLength)return null;
      for(let i=0;i<bytes.byteLength;i++)if(bytes[i]!==original.charCodeAt(i))return null;
      return path;
    }
    function releaseAttachment(entry){
      if(--entry.refs)return;
      if(attachments.get(entry.path)===entry)attachments.delete(entry.path);
      if(entry.generation===generation)decodedBytes-=entry.bytes;
      decodes.delete(entry);releaseReservation(entry);
    }
    function releaseSoundData(sound,keepPath=null){
      if(sound.attachment){
        if(sound.attachment.path!==keepPath){releaseAttachment(sound.attachment);sound.attachment=null;}
      }else decodedBytes-=sound.bytes;
      sound.buffer=null;sound.pcmBytes=null;sound.bytes=0;
      syncLegacySlot(sound);
    }
    const current=token=>!disposed&&token.generation===generation&&token.sound.load===token;
    function cancelLoad(record){
      const token=record.load;if(!token)return;setLoad(record,null);
      if(record.attachment)releaseSoundData(record);
      const probe=token.opaqueProbe;token.opaqueProbe=null;
      const pendingChannels=[...playing].filter(channel=>channel.sound===record&&!record.buffer&&!record.opaqueAudioUrl);
      cleanupAll([()=>probe?.cleanup?.(),()=>token.loader.close(),()=>{if(!token.decoding)releaseReservation(token);},
        ...pendingChannels.map(channel=>()=>stop(channel)),changed]);
    }
    function ioFailure(record,message){
      for(const channel of [...playing])if(channel.sound===record&&!record.buffer&&!record.opaqueAudioUrl)stop(channel);
      lastError=message;changed();
      return emit(record.receiver,new net.IOErrorEvent('ioError',false,false,message));
    }
    async function decode(token){
      let allocation=token;
      try{
        const bytes=binary.toBytes(token.loader.data);token.loader.data.clear();
        if(!current(token))return;
        const inaccessible=Boolean(token.sound.inaccessible);
        const ctx=ensureContext(),profile=formats.inspect(bytes,ctx.sampleRate);
        const path=embeddedPath(token,bytes);
        const metadata=!inaccessible&&token.sound.legacyOwner&&typeof wasm?.as2_sound_metadata==='function'?JSON.parse(wasm.as2_sound_metadata(bytes)):null;
        let emitId3=false;
        if(!inaccessible&&typeof wasm?.as3_sound_inspect_id3_json==='function'){
          try{
            const id3=JSON.parse(wasm.as3_sound_inspect_id3_json(bytes));
            if(id3){
              token.sound.id3Info=createId3Info(id3);
              emitId3=[id3.album,id3.artist,id3.comment,id3.genre,id3.songName,id3.track,id3.year].some(v=>v!==null&&v!==undefined);
            }
          }catch(_){}
        }
        if(token.sound.attachment&&token.sound.attachment.path!==path)releaseSoundData(token.sound);
        if(path){
          // A reference belongs to this waiter until it commits to the Sound.
          // Reattaching the same linkage can transfer its existing reference.
          allocation=attachments.get(path)||{path,generation,refs:0,bytes:0,reserved:0};
          if(!token.sound.attachment)allocation.refs++;
          token.sound.attachment=null;
          attachments.set(path,allocation);
        }
        token.decoding=true;
        if(!allocation.promise){
          reserveDecode(allocation,profile.decodedBytes);
          allocation.promise=ctx.decodeAudioData(bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength));
        }
        const buffer=await allocation.promise;
        if(!current(token))return;
        if(!allocation.bytes){
          const actual=buffer.length*buffer.numberOfChannels*4;
          if(!Number.isSafeInteger(actual)||actual<1||actual>allocation.reserved||!Number.isFinite(buffer.duration)||buffer.duration<=0)throw new RangeError('Decoded audio exceeds its preflight PCM reservation.');
          if(!inaccessible&&typeof buffer.getChannelData==='function'){
            allocation.pcmBytes=audioBufferToCanonicalPcm(buffer);
          }else if(!inaccessible&&typeof wasm?.as3_sound_decode_compressed==='function'){
            try{allocation.pcmBytes=unpackCompressed(wasm.as3_sound_decode_compressed(bytes)).pcm;}catch(_){}
          }
          decodedBytes-=allocation.reserved-actual;allocation.reserved=0;allocation.bytes=actual;
          decodes.delete(allocation);
        }
        if(inaccessible)token.sound.id3Info=createId3Info();
        if(allocation!==token)token.sound.attachment=allocation;
        token.sound.buffer=buffer;token.sound.bytes=allocation.bytes;token.sound.pcmBytes=allocation.pcmBytes||null;
        setLoad(token.sound,null);token.committed=true;
        changed();
        if(emitId3&&!disposed&&token.generation===generation&&token.sound.loadEpoch===token.loadEpoch){
          emit(token.sound.receiver,new events.Event('id3'));
        }
        if(metadata){
          for(const warning of metadata.warnings)console.warn('NeoFlash AS2 Sound:',warning);
          const owner=token.sound.legacyOwner;
          for(const snapshot of metadata.snapshots){
            if(disposed||token.generation!==generation||token.sound.loadEpoch!==token.loadEpoch)return;
            owner.id3=snapshot;legacyCallback(owner,'onID3',[]);
            if(disposed||token.generation!==generation||token.sound.loadEpoch!==token.loadEpoch)return;
            options.afterEvent?.();
          }
        }
        if(disposed||token.generation!==generation||token.sound.loadEpoch!==token.loadEpoch)return;
        if(emit(token.sound.receiver,new events.Event('complete'))&&token.generation===generation)flush();
      }catch(error){
        if(token.committed){if(!disposed&&token.generation===generation)report(error);return;}
        if(allocation!==token&&attachments.get(allocation.path)===allocation)attachments.delete(allocation.path);
        if(!current(token))return;
        if(token.sound.attachment)releaseSoundData(token.sound);
        setLoad(token.sound,null);releaseReservation(allocation);changed();
        try{ioFailure(token.sound,message(error));}catch(callbackError){if(!disposed&&token.generation===generation)report(callbackError);}
      }finally{
        token.decoding=false;
        if(allocation===token){decodes.delete(token);releaseReservation(token);}
        else if(!token.committed)releaseAttachment(allocation);
      }
    }
    function resolveCrossOriginHttpUrl(rawUrl){
      if(typeof rawUrl!=='string'||!rawUrl||/^data:/i.test(rawUrl))return null;
      if(typeof net.mediaSource!=='function')return null;
      let src;try{src=net.mediaSource(rawUrl);}catch(_){return null;}
      if(!src||src.kind!=='http'||typeof src.url!=='string')return null;
      let parsed;try{parsed=new URL(src.url);}catch(_){return null;}
      if(!['http:','https:'].includes(parsed.protocol))return null;
      const pubOrigin=typeof net.publicationOrigin==='function'?net.publicationOrigin():(typeof global.location?.origin==='string'?global.location.origin:null);
      if(!pubOrigin)return null;
      return pubOrigin==='null'||parsed.origin!==pubOrigin?parsed.href:null;
    }
    function loadOpaqueAudio(token,httpUrl,fallbackText){
      const record=token.sound;
      const el=makeAudioElement();
      if(!el){setLoad(record,null);changed();ioFailure(record,fallbackText);return;}
      el.muted=true;el.volume=0;el.preload='metadata';
      let cleaned=false;
      const onLoaded=()=>{
        if(cleaned)return;
        const dur=Number.isFinite(el.duration)&&el.duration>0?el.duration:0;
        cleanup();
        if(!current(token))return;
        record.inaccessible=true;record.opaqueAudioUrl=httpUrl;record.opaqueDuration=dur;
        record.id3Info=createId3Info();record.pcmBytes=null;record.url=httpUrl;setLoad(record,null);
        changed();
        if(emit(record.receiver,new events.Event('complete'))&&token.generation===generation)flush();
      };
      const onError=()=>{
        if(cleaned)return;
        cleanup();
        if(!current(token))return;
        setLoad(record,null);changed();
        ioFailure(record,fallbackText);
      };
      const cleanup=()=>{
        if(cleaned)return;
        cleaned=true;
        token.opaqueProbe=null;
        el.removeEventListener('loadedmetadata',onLoaded);
        el.removeEventListener('error',onError);
        try{el.pause();el.removeAttribute('src');el.load?.();}catch(_){}
      };
      token.opaqueProbe={el,cleanup};
      el.addEventListener('loadedmetadata',onLoaded);
      el.addEventListener('error',onError);
      el.src=httpUrl;
      el.load?.();
    }
    function load(record,request,loaderContext){
      if(loaderContext!==null&&loaderContext!==undefined&&!loaderContexts.has(loaderContext))throw new TypeError('Sound.load loaderContext requires SoundLoaderContext or null.');
      if(!net.URLRequest.__nfIs(request))throw new TypeError('Sound.load requires URLRequest.');
      if(request.method!=='GET'||request.data!==null)fail('Sound loading methods other than GET without request data');
      if(record.buffer||record.opaqueAudioUrl)throw new Error('This Sound already contains decoded audio. Create a new Sound for another resource.');
      const lc=loaderContext?loaderContexts.get(loaderContext):null;
      record.bufferTime=lc?lc.bufferTime:mixerBufferTime;
      record.checkPolicyFile=lc?Boolean(lc.checkPolicyFile):false;
      cancelLoad(record);used=true;lastError='';
      record.inaccessible=false;record.opaqueAudioUrl=null;record.opaqueDuration=0;
      const loader=new net.URLLoader();loader.dataFormat='binary';record.url=request.url;
      const token={sound:record,loader,generation,reserved:0,opaqueProbe:null,loadEpoch:record.loadEpoch=(record.loadEpoch||0)+1};setLoad(record,token);
      for(const name of ['open','progress','httpStatus'])loader.addEventListener(name,event=>{
        if(!current(token))return;
        record.loadedBytes=loader.bytesLoaded;record.total=loader.bytesTotal;
        if(name==='httpStatus'){
          token.http=true;
          if(typeof event.responseURL==='string'&&event.responseURL)record.url=event.responseURL;
          if(event.__nfCorsAccessible===false)record.inaccessible=true;
        }
        emit(record.receiver,event.clone());
      });
      loader.addEventListener('ioError',event=>{
        if(!current(token))return;
        if(record.attachment)releaseSoundData(record);
        record.loadedBytes=loader.bytesLoaded;record.total=loader.bytesTotal;
        const crossUrl=(typeof options.createAudio==='function'||typeof global.document?.createElement==='function')?resolveCrossOriginHttpUrl(request.url):null;
        if(crossUrl){
          loadOpaqueAudio(token,crossUrl,event.text);
          return;
        }
        setLoad(record,null);changed();ioFailure(record,event.text);
      });
      loader.addEventListener('complete',()=>{if(!current(token))return;record.loadedBytes=loader.bytesLoaded;record.total=loader.bytesTotal;void decode(token);});
      try{loader.load(request);}catch(error){if(record.attachment)releaseSoundData(record);setLoad(record,null);throw error;}changed();
    }
    class Sound extends events.EventDispatcher {
      constructor(request=null,loaderContext=null){
        super();open();if(soundRecords.size>=maxSounds)throw new RangeError(`This publication supports at most ${maxSounds} Sound objects before Restart.`);
        if(loaderContext!==null&&loaderContext!==undefined&&!loaderContexts.has(loaderContext))throw new TypeError('Sound constructor loaderContext requires SoundLoaderContext or null.');
        const record={receiver:this,generation,load:null,buffer:null,pcmBytes:null,extractPosition:0,id3Info:createId3Info(),bytes:0,loadedBytes:0,total:0,url:null,inaccessible:false,opaqueAudioUrl:null,opaqueDuration:0};sounds.set(this,record);soundRecords.add(record);Object.assign(this,hub.methods(this));Object.seal(this);
        if(request!==null)load(record,request,loaderContext);
      }
      load(request,loaderContext=null){load(state(this,sounds),request,loaderContext);}
      close(){cancelLoad(state(this,sounds));}
      play(startTime=0,loops=0,soundTransform=null){return play(state(this,sounds),startTime,loops,soundTransform);}
      get length(){const r=state(this,sounds);return ((r.buffer?.duration??r.opaqueDuration)||0)*1000;}
      get bytesLoaded(){return state(this,sounds).loadedBytes;}get bytesTotal(){return state(this,sounds).total;}get url(){return state(this,sounds).url;}
      get isBuffering(){return !!state(this,sounds).load;}
      get id3(){return state(this,sounds).id3Info;}
      get isURLInaccessible(){return Boolean(state(this,sounds).inaccessible);}
      extract(target,length,startPosition=-1){
        const record=state(this,sounds);
        binary.toBytes(target);
        if(record.inaccessible){
          const err=new Error(`SecurityError: Error #2122: Security sandbox violation: Sound.extract cannot access ${record.url||'inaccessible media'}. A policy file is required, but the checkPolicyFile flag was not set when this media was loaded.`);
          err.name='SecurityError';err.errorID=2122;throw err;
        }
        const requested=Math.floor(Number(length));
        if(!Number.isFinite(requested)||requested<0)throw new RangeError('Sound.extract length must be nonnegative.');
        if(record.pcmBytes&&typeof wasm?.as3_sound_extract_f32==='function'){
          const out=wasm.as3_sound_extract_f32(record.pcmBytes,requested,Number(startPosition),record.extractPosition||0,true);
          const view=new DataView(out.buffer,out.byteOffset,out.byteLength);
          const extractedFrames=Math.floor(view.getFloat64(0,true));
          record.extractPosition=Math.floor(view.getFloat64(8,true));
          for(let i=0;i<extractedFrames*2;i++)target.writeFloat(view.getFloat32(16+i*4,true));
          return extractedFrames;
        }
        const totalFrames=record.pcmBytes?(record.pcmBytes.byteLength>>>3):(record.buffer?Math.floor(record.buffer.duration*44100):0);
        const startFrame=startPosition<0?(record.extractPosition||0):Math.floor(Number(startPosition));
        if(startFrame<0||startFrame>=totalFrames||requested===0){
          record.extractPosition=Math.max(0,totalFrames);
          return 0;
        }
        const extractedFrames=Math.min(requested,Math.max(0,totalFrames-startFrame));
        record.extractPosition=startFrame+extractedFrames;
        for(let i=0;i<extractedFrames*2;i++)target.writeFloat(0);
        return extractedFrames;
      }
      loadCompressedDataFromByteArray(bytes,bytesLength){
        const record=state(this,sounds),raw=binary.toBytes(bytes),pos=Number(bytes.position)||0,len=Math.trunc(Number(bytesLength));
        if(!Number.isFinite(len)||len<=0||pos+len>raw.byteLength)throw new RangeError('Sound.loadCompressedDataFromByteArray bytesLength exceeds available bytes.');
        const slice=raw.subarray(pos,pos+len);
        bytes.position=pos+len;
        if(typeof wasm?.as3_sound_decode_compressed!=='function')throw new Error('Rust compressed audio decoder is unavailable.');
        let unpacked;try{unpacked=unpackCompressed(wasm.as3_sound_decode_compressed(slice));}catch(err){const e=new Error(message(err));e.name='IOError';throw e;}
        const pcm=unpacked.pcm,sampleCount=pcm.byteLength>>>3;
        cancelLoad(record);
        const decodeEpoch=record.loadEpoch=(record.loadEpoch||0)+1;
        record.inaccessible=false;record.opaqueAudioUrl=null;record.opaqueDuration=0;
        record.pcmBytes=pcm;record.extractPosition=0;record.bytes=pcm.byteLength;record.loadedBytes=len;record.total=len;
        record.buffer=createPcmAudioBuffer(pcm,sampleCount,44100);
        const isWav=slice.byteLength>=12&&slice[0]===0x52&&slice[1]===0x49&&slice[2]===0x46&&slice[3]===0x46&&slice[8]===0x57&&slice[9]===0x41&&slice[10]===0x56&&slice[11]===0x45;
        if(!isWav){
          let ctx=null;
          try{ctx=ensureContext();}catch(_){ctx=null;}
          if(ctx&&typeof ctx.decodeAudioData==='function'){
            const abCopy=slice.buffer.slice(slice.byteOffset,slice.byteOffset+slice.byteLength);
            const applyDecoded=decodedBuf=>{
              if(disposed||record.generation!==generation||record.loadEpoch!==decodeEpoch)return;
              if(!decodedBuf||!(decodedBuf.length>0)||!Number.isFinite(decodedBuf.duration)||decodedBuf.duration<=0)return;
              record.buffer=decodedBuf;
              const realPcm=audioBufferToCanonicalPcm(decodedBuf);
              if(realPcm){record.pcmBytes=realPcm;record.bytes=realPcm.byteLength;}
              for(const ch of playing){
                if(ch.sound!==record||ch.stopped||!ch.started||!ch.source)continue;
                const curPosSec=Math.min(decodedBuf.duration,Math.max(0,position(ch)/1000));
                const oldSrc=ch.source;ch.source=null;ch.started=false;
                oldSrc.onended=null;try{oldSrc.stop();oldSrc.disconnect();}catch(_){}
                ch.offset=curPosSec;ch.position=curPosSec*1000;
                startChannel(ch);
              }
              changed();
            };
            try{
              const maybePromise=ctx.decodeAudioData(abCopy);
              if(maybePromise&&typeof maybePromise.then==='function')maybePromise.then(applyDecoded,()=>{});
              else if(maybePromise)applyDecoded(maybePromise);
            }catch(_){}
          }
        }
        if(unpacked.meta?.id3){
          record.id3Info=createId3Info(unpacked.meta.id3);
          emit(this,new events.Event('id3'));
        }else if(typeof wasm?.as3_sound_inspect_id3_json==='function'){
          try{const id3=JSON.parse(wasm.as3_sound_inspect_id3_json(slice));if(id3){record.id3Info=createId3Info(id3);if([id3.album,id3.artist,id3.comment,id3.genre,id3.songName,id3.track,id3.year].some(v=>v!==null&&v!==undefined))emit(this,new events.Event('id3'));}}catch(_){}
        }
      }
      loadPCMFromByteArray(bytes,samples,format='float',stereo=true,sampleRate=44100){
        const record=state(this,sounds),raw=binary.toBytes(bytes),pos=Number(bytes.position)||0,count=Math.trunc(Number(samples));
        if(!Number.isFinite(count)||count<0)throw new RangeError('Sound.loadPCMFromByteArray samples must be nonnegative.');
        if(typeof stereo!=='boolean')throw new TypeError('Sound.loadPCMFromByteArray stereo requires a Boolean.');
        const fmt=String(format);
        if(fmt!=='float'&&fmt!=='short'){const err=new RangeError(`Unsupported PCM format: ${fmt}`);err.name='ArgumentError';throw err;}
        const bytesPerFrame=(fmt==='short'?2:4)*(stereo?2:1),byteLen=count*bytesPerFrame;
        if(pos+byteLen>raw.byteLength){const err=new Error('End of file was encountered.');err.name='EOFError';throw err;}
        const slice=raw.subarray(pos,pos+byteLen);
        bytes.position=pos+byteLen;
        if(typeof wasm?.as3_sound_decode_pcm!=='function')throw new Error('Rust PCM audio decoder is unavailable.');
        let pcm;try{pcm=wasm.as3_sound_decode_pcm(slice,count,fmt,stereo,Number(sampleRate),bytes.endian==='littleEndian');}catch(err){const e=new RangeError(message(err));e.name='ArgumentError';throw e;}
        const sampleCount=pcm.byteLength>>>3;
        cancelLoad(record);
        record.inaccessible=false;record.opaqueAudioUrl=null;record.opaqueDuration=0;
        record.pcmBytes=pcm;record.extractPosition=0;record.bytes=pcm.byteLength;record.loadedBytes=byteLen;record.total=byteLen;
        record.buffer=createPcmAudioBuffer(pcm,sampleCount,44100);
      }
    }
    function legacyCallback(record,name,args){
      if(disposed||record.generation!==generation)return;
      const fn=record.receiver[name];if(disposed||record.generation!==generation)return;
      if(typeof fn==='function')Reflect.apply(fn,record.receiver,args);
    }
    function legacyStateOf(record){
      if(!record.target||(typeof record.target!=='object'&&typeof record.target!=='function'))return record;
      let st=targetStates.get(record.target);
      if(!st||st.generation!==generation){
        st={generation,volume:100,pan:0,matrix:null,owners:new Set()};
        targetStates.set(record.target,st);
      }
      if(record.slot)record.slot.owners=st.owners;
      st.owners.add(record.slot||record);
      return st;
    }
    function legacyOwnersOf(st,record){
      return st===record?[record]:[...st.owners].map(item=>item.ref?liveSound(item)?.legacyOwner:item).filter(item=>item?.generation===generation);
    }
    function legacyMatrix(st,patch={}){
      if(typeof wasm?.as2_sound_transform!=='function')throw new Error('AS2 Sound transforms require the current Rust runtime; re-export this publication.');
      const base=st.matrix?{state:st.matrix.state}:{pan:st.pan,volume:st.volume};
      return JSON.parse(wasm.as2_sound_transform(JSON.stringify({...base,...patch})));
    }
    function applyLegacyMatrix(record,result){
      const st=legacyStateOf(record);
      st.matrix=result;st.volume=result.state.volume;st.pan=result.pan;
      record.matrix=result;record.volume=result.state.volume;record.pan=result.pan;
      for(const owner of legacyOwnersOf(st,record)){
        owner.matrix=result;owner.volume=result.state.volume;owner.pan=result.pan;
        for(const channel of owner.owned){
          const value=state(channel,channels);value.matrix=result;
          applyLiveChannelTransform(value);
        }
      }
    }
    function replaceLegacySound(record,path=null){
      stopLegacy(record);
      const sound=state(record.sound,sounds);
      cancelLoad(sound);releaseSoundData(sound,path);
      sound.opaqueAudioUrl=null;sound.opaqueDuration=0;sound.inaccessible=false;
      record.id3=undefined;record.channel=null;
    }
    class LegacySound {
      constructor(...args){
        open();if(args.length>1)throw new TypeError('AS2 Sound accepts at most one optional target MovieClip.');
        const target=args.length===0?null:(typeof options.resolveSoundTarget==='function'?options.resolveSoundTarget(args[0]):(args[0]??null));
        const sound=new Sound(),record={receiver:this,target,generation,sound,volume:100,pan:0,matrix:null,id3:undefined,channel:null,owned:new Set(),checkPolicyFile:false,streaming:false,attachedId:null,externalSource:false};legacy.set(this,record);sounds.get(sound).legacyOwner=record;
        soundRecords.trackLegacy(sounds.get(sound));
        if(target!==null){const st=legacyStateOf(record);record.volume=st.volume;record.pan=st.pan;record.matrix=st.matrix;}
        sound.addEventListener('complete',()=>{if(record.streaming){try{this.start(0,1);}catch(_){}}legacyCallback(record,'onLoad',[true]);});sound.addEventListener('ioError',()=>legacyCallback(record,'onLoad',[false]));
      }
      loadSound(url,isStreaming=false){
        const record=state(this,legacy);
        if(typeof isStreaming!=='boolean')throw new TypeError('AS2 Sound.loadSound isStreaming requires a Boolean.');
        replaceLegacySound(record);
        record.attachedId=null;record.externalSource=true;record.streaming=isStreaming;
        record.sound.load(new net.URLRequest(url),new SoundLoaderContext(1000,record.checkPolicyFile));
      }
      start(offset=0,loops=1){
        const record=state(this,legacy);number(offset,'AS2 Sound secondOffset',0,2147483.647);if(!Number.isInteger(loops)||loops<1||loops>10001)throw new RangeError('AS2 Sound loops requires a total play count from 1 through 10001.');
        const sound=state(record.sound,sounds);if(!sound.buffer&&!sound.opaqueAudioUrl&&!sound.load)return;
        const st=legacyStateOf(record);
        const channel=play(sound,offset*1000,loops-1,new SoundTransform(st.volume/100,st.pan/100),st.matrix);record.channel=channel;record.owned.add(channel);
        channel.addEventListener('soundComplete',()=>legacyCallback(record,'onSoundComplete',[]));
      }
      stop(...args){
        const record=state(this,legacy);
        if(args.length>1)throw new TypeError('AS2 Sound.stop accepts at most one optional linkage id.');
        if(args.length===1&&args[0]!==undefined){
          if(typeof args[0]!=='string')throw new TypeError('AS2 Sound.stop linkage id requires a String.');
          const wanted=args[0];
          if(record.target!==null){
            const st=legacyStateOf(record);
            for(const owner of legacyOwnersOf(st,record))if(owner.attachedId===wanted)stopLegacy(owner);
          }else{for(const item of soundRecords)if(item.legacyOwner&&item.legacyOwner.generation===generation&&item.legacyOwner.attachedId===wanted)stopLegacy(item.legacyOwner);}
          return;
        }
        if(record.target!==null){
          const st=legacyStateOf(record);
          for(const owner of legacyOwnersOf(st,record))stopLegacy(owner);
          return;
        }
        // With no target MovieClip an attached sound controls the movie.
        // An external loadSound transport still owns only its own channels.
        if(!record.externalSource){
          stopAllLegacySounds();
          options.onStopAll?.();
          return;
        }
        stopLegacy(record);
      }
      getVolume(){const record=state(this,legacy);return record.target===null?legacyVolume:legacyStateOf(record).volume;}
      setVolume(value){
        const record=state(this,legacy);number(value,'AS2 Sound volume',0,100);
        if(record.target===null){
          legacyVolume=value;updateMaster();notifyMixerChanged();return;
        }
        const st=legacyStateOf(record);
        if(st.matrix){applyLegacyMatrix(record,legacyMatrix(st,{volume:value}));return;}
        st.volume=value;record.volume=value;
        for(const owner of legacyOwnersOf(st,record)){
          owner.volume=value;
          for(const channel of owner.owned)channel.soundTransform=new SoundTransform(st.volume/100,st.pan/100);
        }
      }
      getPan(){return legacyStateOf(state(this,legacy)).pan;}
      setPan(value){
        const record=state(this,legacy);number(value,'AS2 Sound pan',-100,100);
        const st=legacyStateOf(record);
        if(st.matrix){applyLegacyMatrix(record,legacyMatrix(st,{pan:value}));return;}
        st.pan=value;record.pan=value;
        for(const owner of legacyOwnersOf(st,record)){
          owner.pan=value;
          for(const channel of owner.owned)channel.soundTransform=new SoundTransform(st.volume/100,st.pan/100);
        }
      }
      get position(){const record=state(this,legacy);return record.channel?record.channel.position:0;}
      get duration(){return state(this,legacy).sound.length;}
      getBytesLoaded(){return state(this,legacy).sound.bytesLoaded;}getBytesTotal(){return state(this,legacy).sound.bytesTotal;}
      attachSound(id){
        const record=state(this,legacy);if(typeof id!=='string')throw new TypeError('AS2 attachSound requires a bundled audio resource ID.');
        if(typeof player?.as2_sound_resource!=='function')throw new Error('AS2 attachSound requires the current Rust runtime; re-export this publication.');
        const path=JSON.parse(player.as2_sound_resource(id));
        replaceLegacySound(record,path);
        record.attachedId=path===null?null:id;record.externalSource=false;record.streaming=false;
        if(path===null)return;
        record.sound.load(new net.URLRequest(path));
      }
      getTransform(){const record=state(this,legacy),st=legacyStateOf(record),value=(st.matrix||legacyMatrix(st)).state;return {ll:value.ll,lr:value.lr,rl:value.rl,rr:value.rr};}
      setTransform(value){const record=state(this,legacy),st=legacyStateOf(record);if(value===null||typeof value!=='object')throw new TypeError('AS2 Sound.setTransform requires an object.');const patch={};for(const key of ['ll','lr','rl','rr'])if(Object.prototype.hasOwnProperty.call(value,key)){patch[key]=value[key];if(typeof patch[key]!=='number'||!Number.isFinite(patch[key]))throw new TypeError('AS2 Sound transform coefficients must be finite numbers.');}applyLegacyMatrix(record,legacyMatrix(st,{patch}));}
      get id3(){return state(this,legacy).id3;}
      get checkPolicyFile(){return state(this,legacy).checkPolicyFile;}set checkPolicyFile(value){const record=state(this,legacy);if(typeof value!=='boolean')throw new TypeError('AS2 Sound.checkPolicyFile requires a Boolean.');record.checkPolicyFile=value;}
    }
    for(const[Ctor,name,table]of [[Sound,'Sound',sounds],[SoundChannel,'SoundChannel',channels],[SoundTransform,'SoundTransform',transforms],[ID3Info,'ID3Info',id3Infos],[SoundLoaderContext,'SoundLoaderContext',loaderContexts],[LegacySound,'AS2 Sound',legacy]]){
      Ctor.__nfIs=value=>table.has(value);Ctor.__nfInitialize=()=>fail(name+' native subclassing');Object.defineProperty(Ctor,Symbol.hasInstance,{value:Ctor.__nfIs});
    }
    function stopLegacy(record){for(const channel of record.owned)channel.stop();record.owned.clear();}
    function releaseLegacyMedia(owned){
      if(disposed||resetting)return;
      for(const sound of [...soundRecords]){
        const record=sound.legacyOwner;
        if(record){
          if(!owned(record.receiver))continue;
          // Sound.stop() without a target would also stop the parent movie.
          replaceLegacySound(record);
          soundRecords.delete(sound);
          legacy.delete(record.receiver);
          sounds.delete(record.sound);
        }else if(sound.receiver&&owned(sound.receiver)){
          cancelLoad(sound);
          for(const ch of [...playing])if(ch.sound===sound)stop(ch);
          soundRecords.delete(sound);
          sounds.delete(sound.receiver);
        }
      }
    }
    function stopAllLegacySounds(){open();for(const record of soundRecords)if(record.legacyOwner)stopLegacy(record.legacyOwner);}
    // AS3 SoundMixer.stopAll(): every scripted channel of this publication (timeline voices via timeline()).
    function stopAllChannels(){open();for(const record of [...playing])stop(record);}
    class SoundMixer {
      constructor(){throw new TypeError('SoundMixer cannot be instantiated.');}
      static stopAll(){stopAllChannels();options.onStopAll?.();}
      static areSoundsInaccessible(){open();for(const ch of playing)if(!ch.stopped&&ch.sound?.inaccessible)return true;return false;}
      static get bufferTime(){open();return mixerBufferTime;}
      static set bufferTime(value){open();mixerBufferTime=Math.trunc(Number(value))||0;}
      static get soundTransform(){open();const st=new SoundTransform(mixerTransform.volume,mixerTransform.pan);Object.assign(transforms.get(st),mixerTransform);return st;}
      static set soundTransform(value){open();mixerTransform=transformCopy(value);notifyMixerChanged();}
      static computeSpectrum(outputArray,FFTMode=false,stretchFactor=0){
        open();binary.toBytes(outputArray);
        if(SoundMixer.areSoundsInaccessible()){
          const err=new Error('SecurityError: Error #2121: Security sandbox violation: SoundMixer.computeSpectrum cannot access inaccessible sound media.');
          err.name='SecurityError';err.errorID=2121;throw err;
        }
        const windowFrames=Math.max(512,Math.min(4096,256*(Math.max(1,Math.trunc(Number(stretchFactor))||1))));
        const mixed=new Uint8Array(windowFrames*8),mixedView=new DataView(mixed.buffer);
        let hasMixed=false;
        const mll=mixerTransform.leftToLeft,mrl=mixerTransform.rightToLeft,mlr=mixerTransform.leftToRight,mrr=mixerTransform.rightToRight;
        for(const ch of playing){
          const pcm=ch.sound?.pcmBytes;
          if(!pcm||ch.stopped)continue;
          const totalFrames=pcm.byteLength>>>3;
          if(totalFrames<=0)continue;
          const offsetFrames=Math.max(0,Math.floor((position(ch)/1000)*44100));
          const srcView=new DataView(pcm.buffer,pcm.byteOffset,pcm.byteLength);
          const t=ch.transform||{leftToLeft:1,rightToLeft:0,leftToRight:0,rightToRight:1};
          for(let i=0;i<windowFrames;i++){
            const idx=offsetFrames+i;
            if(idx>=totalFrames)break;
            const rawL=srcView.getFloat32(idx*8,true),rawR=srcView.getFloat32(idx*8+4,true);
            const chL=rawL*t.leftToLeft+rawR*t.rightToLeft,chR=rawL*t.leftToRight+rawR*t.rightToRight;
            const outL=chL*mll+chR*mrl,outR=chL*mlr+chR*mrr;
            mixedView.setFloat32(i*8,Math.max(-1,Math.min(1,mixedView.getFloat32(i*8,true)+outL)),true);
            mixedView.setFloat32(i*8+4,Math.max(-1,Math.min(1,mixedView.getFloat32(i*8+4,true)+outR)),true);
          }
          hasMixed=true;
        }
        let pcmSlice=mixed;
        if(!hasMixed){
          let pcm=null;
          for(const rec of soundRecords){if(rec.pcmBytes){pcm=rec.pcmBytes;break;}}
          pcmSlice=pcm?pcm:new Uint8Array(0);
        }
        let specBytes;
        if(typeof wasm?.as3_sound_compute_spectrum==='function'){
          specBytes=wasm.as3_sound_compute_spectrum(pcmSlice,Boolean(FFTMode),Math.trunc(Number(stretchFactor))||0,true);
        }else{
          specBytes=new Uint8Array(2048);
        }
        outputArray.position=0;
        const view=new DataView(specBytes.buffer,specBytes.byteOffset,specBytes.byteLength);
        for(let i=0;i<512;i++)outputArray.writeFloat(view.getFloat32(i*4,true));
        outputArray.position=0;
      }
    }
    SoundMixer.__nfIs=()=>false;
    SoundMixer.__nfInitialize=()=>{throw new TypeError('SoundMixer cannot be subclassed.');};
    Object.defineProperty(SoundMixer,Symbol.hasInstance,{value:()=>false});
    // Timeline sounds. Voices are scheduled from Rust SoundCommands; buffers are decoded once
    // per resource and session. Before the browser allows audio, streams wait and resume at
    // their timeline position on Enable audio; Event/Start sounds of that period are skipped.
    const resourcePaths=new Map((options.resources||[]).map(resource=>[resource.id,resource.path]));
    const buffers=new Map(),voices=new Set(),now=options.now||(()=>(global.performance?.now?.()??Date.now())/1000);
    function registerResources(list){
      open();const ids=[];
      for(const resource of list||[]){
        if(resource&&typeof resource.id==='string'&&typeof resource.path==='string'){
          resourcePaths.set(resource.id,resource.path);ids.push(resource.id);
        }
      }
      return ids;
    }
    function unregisterResources(ids){
      if(disposed)return;
      const cleanup=[];
      for(const id of ids||[]){
        resourcePaths.delete(id);
        const entry=buffers.get(id);buffers.delete(id);
        if(entry){decodedBytes-=entry.bytes;entry.bytes=0;entry.buffer=null;}
        cleanup.push(()=>dropVoices(id),()=>entry?.abort?.abort());
      }
      cleanupAll(cleanup);
    }
    let blockedEvents=0;
    function timelineBuffer(id){
      let entry=buffers.get(id);if(entry)return entry;
      entry={generation,buffer:null,error:null,reserved:0,bytes:0,abort:null};buffers.set(id,entry);
      const path=resourcePaths.get(id),currentEntry=()=>!disposed&&entry.generation===generation&&buffers.get(id)===entry;
      const failEntry=error=>{if(!currentEntry())return;entry.error=error;try{dropVoices(id);}finally{report(error);}};
      const decodeBytes=async(bytes)=>{
        try{
          if(!currentEntry())return;
          const ctx=ensureContext(),profile=formats.inspect(bytes,ctx.sampleRate);
          reserveDecode(entry,profile.decodedBytes);
          const buffer=await ctx.decodeAudioData(bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength));
          if(!currentEntry())return;
          const actual=buffer?.length*buffer?.numberOfChannels*4;
          if(!Number.isSafeInteger(actual)||actual<1||actual>entry.reserved||!Number.isFinite(buffer.duration)||buffer.duration<=0)throw new RangeError('Timeline sound exceeds its preflight PCM reservation.');
          decodedBytes-=entry.reserved-actual;entry.reserved=0;entry.bytes=actual;entry.buffer=buffer;
          flushVoices();changed();
        }finally{
          decodes.delete(entry);releaseReservation(entry);
        }
      };
      try{
        if(!path)throw new Error(`Timeline sound resource ${id} is not embedded in this publication. Re-export the project.`);
        const src=net.mediaSource(path);
        if(src.kind==='http'&&src.url){
          if(typeof global.fetch!=='function')throw new Error('Externalized timeline audio requires browser fetch.');
          entry.abort=typeof global.AbortController==='function'?new global.AbortController():null;
          global.fetch(src.url,entry.abort?{signal:entry.abort.signal}:undefined).then(resp=>{if(!resp.ok)throw new Error(`Timeline audio HTTP ${resp.status}`);return resp.arrayBuffer();}).then(buf=>{
            if(!currentEntry())return;
            return decodeBytes(new Uint8Array(buf));
          }).catch(failEntry);
        }else{
          decodeBytes(src.bytes).catch(failEntry);
        }
      }catch(error){failEntry(error);}
      return entry;
    }
    function dropVoices(id){for(const voice of [...voices])if(voice.resource===id)stopVoice(voice);}
    function stopVoice(voice){
      voices.delete(voice);const source=voice.source;voice.source=null;
      if(source){source.onended=null;try{source.stop();}catch(_){}}
      for(const node of voice.nodes)try{node.disconnect();}catch(_){}
      voice.nodes=[];changed();
    }
    function connectEnvelope(voice,source,start,length){
      // Rust supplies the envelope points; this only maps them onto per-channel gain automation.
      const points=voice.envelope.length?voice.envelope:[[0,1,1]];
      if(points.length===1&&points[0][1]===1&&points[0][2]===1){source.connect(master);return [];}
      if(typeof context.createChannelSplitter!=='function'||typeof context.createChannelMerger!=='function'){source.connect(master);return [];}
      const input=context.createGain(),splitter=context.createChannelSplitter(2),merger=context.createChannelMerger(2),gains=[context.createGain(),context.createGain()];
      input.channelCount=2;input.channelCountMode='explicit';input.channelInterpretation='speakers';
      source.connect(input);input.connect(splitter);
      gains.forEach((gain,channel)=>{
        splitter.connect(gain,channel);gain.connect(merger,0,channel);
        const origin=start-voice.offset;
        points.forEach(([position,left,right],index)=>{
          const level=channel?right:left,time=Math.max(0,origin+position*length);
          if(index===0)gain.gain.setValueAtTime(level,time);else gain.gain.linearRampToValueAtTime(level,time);
        });
      });
      merger.connect(master);return [input,splitter,merger,...gains];
    }
    function startVoice(voice){
      if(voice.source||!unlocked||context?.state!=='running')return;
      const entry=timelineBuffer(voice.resource);if(!entry.buffer)return;
      const buffer=entry.buffer,duration=buffer.duration;
      if(voice.stream)voice.offset+=Math.max(0,now()-voice.requestedAt);
      else if(now()-voice.requestedAt>1){stopVoice(voice);return;}
      const segStart=Math.min(duration,Math.max(0,voice.inPoint||0));
      const segEnd=voice.outPoint!==null?Math.min(duration,voice.outPoint):duration;
      const segDuration=segEnd-segStart;
      if(!(segDuration>0)){stopVoice(voice);return;}
      const total=voice.loopForever?Infinity:segDuration*voice.loops;
      if(voice.offset>=total){stopVoice(voice);return;}
      const source=context.createBufferSource(),start=context.currentTime;
      source.buffer=buffer;source.loop=voice.loopForever||voice.loops>1;
      if(source.loop&&(segStart>0||segEnd<duration)){source.loopStart=segStart;source.loopEnd=segEnd;}
      voice.nodes=connectEnvelope(voice,source,start,Number.isFinite(total)?total:segDuration);
      voice.source=source;voice.startedAt=start;voice.playStartOffset=voice.offset;source.onended=()=>{if(voice.source===source)stopVoice(voice);};
      const playOffset=segStart+(voice.offset%segDuration),playDuration=total-voice.offset;
      if(Number.isFinite(playDuration)&&(segStart>0||segEnd<duration))source.start(start,playOffset,playDuration);
      else source.start(start,playOffset);
      if(Number.isFinite(playDuration))source.stop(start+playDuration);
      changed();
    }
    function flushVoices(){for(const voice of [...voices]){if(disposed)break;try{startVoice(voice);}catch(error){stopVoice(voice);report(error);}}}
    function hasActiveStreams(){
      for(const voice of voices)if(voice.stream&&voice.source)return true;
      return false;
    }
    // Resynchronize running timeline Stream voices when browser frame drops or tab
    // throttling cause the Web Audio clock and Rust timeline playhead to drift > 85 ms.
    function syncStreams(entries,driftThresholdSeconds=0.085){
      if(disposed||!unlocked||context?.state!=='running'||!Array.isArray(entries)||!entries.length)return 0;
      const threshold=Number.isFinite(driftThresholdSeconds)&&driftThresholdSeconds>0?driftThresholdSeconds:0.085;
      let resynced=0;
      for(const pair of entries){
        if(!Array.isArray(pair)||pair.length<2)continue;
        const [channel,expectedOffset]=pair;
        if(typeof channel!=='string'||typeof expectedOffset!=='number'||!Number.isFinite(expectedOffset)||expectedOffset<0)continue;
        for(const voice of [...voices]){
          if(!voice.stream||voice.channel!==channel||!voice.source||typeof voice.startedAt!=='number')continue;
          const actualOffset=(voice.playStartOffset||0)+Math.max(0,context.currentTime-voice.startedAt);
          if(Math.abs(actualOffset-expectedOffset)<=threshold)continue;
          const prevSource=voice.source;voice.source=null;
          if(prevSource){prevSource.onended=null;try{prevSource.stop();}catch(_){}}
          for(const node of voice.nodes)try{node.disconnect();}catch(_){}
          voice.nodes=[];
          voice.offset=expectedOffset;
          voice.requestedAt=now();
          try{startVoice(voice);resynced++;}catch(error){stopVoice(voice);report(error);}
        }
      }
      return resynced;
    }
    // Decode the document's timeline sounds ahead of their first keyframe.
    function preloadTimeline(ids){open();if(!Array.isArray(ids))throw new TypeError('Timeline sound preload requires resource IDs.');for(const id of ids.slice(0,maxSounds))timelineBuffer(String(id));}
    function timeline(commands){
      open();if(!Array.isArray(commands))throw new TypeError('Timeline sound commands must be an array.');
      for(const command of commands){
        const op=command?.op;
        if(op==='stop_all'){for(const voice of [...voices])stopVoice(voice);blockedEvents=0;continue;}
        if(op==='stop'){for(const voice of [...voices])if(!voice.stream&&voice.resource===command.resource)stopVoice(voice);continue;}
        if(op==='stream_stop'){for(const voice of [...voices])if(voice.channel===command.channel)stopVoice(voice);continue;}
        if(op!=='play'&&op!=='stream_start')throw new TypeError(`Unknown timeline sound command ${op}.`);
        if(voices.size>=maxChannels)continue;
        const stream=op==='stream_start';used=true;
        if(stream)for(const voice of [...voices])if(voice.channel===command.channel)stopVoice(voice);
        if(!stream&&command.sync==='start'&&[...voices].some(voice=>voice.resource===command.resource))continue;
        if(!stream&&(!unlocked||context?.state!=='running')){blockedEvents=1;timelineBuffer(command.resource);changed();continue;}
        const inPoint=typeof command.in_point==='number'&&Number.isFinite(command.in_point)?Math.max(0,command.in_point):0;
        const outPoint=typeof command.out_point==='number'&&Number.isFinite(command.out_point)?Math.max(0,command.out_point):null;
        const voice={resource:command.resource,channel:stream?command.channel:null,stream,offset:stream?Number(command.offset)||0:0,
          loops:Math.max(1,command.loops|0),loopForever:command.loop_forever===true,inPoint,outPoint,envelope:Array.isArray(command.envelope)?command.envelope:[],requestedAt:now(),source:null,nodes:[]};
        voices.add(voice);
        try{startVoice(voice);}catch(error){stopVoice(voice);report(error);}
      }
      changed();
    }
    function reset(){
      open();
      const old=context,oldMaster=master,oldVoices=[...voices],oldPlaying=[...playing],oldSounds=[...soundRecords],oldBuffers=[...buffers.values()];
      // Retire first: a host cleanup hook may throw or re-enter the publication.
      resetting=true;generation++;buffers.clear();attachments.clear();blockedEvents=0;unlocked=false;muted=false;legacyVolume=100;used=false;lastError='';resuming=null;
      try{
        cleanupAll([
          ()=>{if(oldMaster)oldMaster.gain.value=0;},
          ...oldBuffers.map(entry=>()=>entry.abort?.abort()),
          ...oldVoices.map(voice=>()=>stopVoice(voice)),
          ...oldPlaying.map(record=>()=>stop(record)),
          ...oldSounds.map(record=>()=>{
            try{cancelLoad(record);}finally{record.buffer=null;record.pcmBytes=null;record.attachment=null;record.bytes=0;record.opaqueAudioUrl=null;record.opaqueDuration=0;record.inaccessible=false;}
          }),
          ()=>oldMaster?.disconnect(),
          ()=>{old?.close()?.catch(error=>{try{global.console?.error?.('NeoFlash Audio cleanup:',error);}catch(_){}});},
        ]);
      }finally{
        context=null;master=null;resetting=false;hub.clear();soundRecords.clear();playing.clear();voices.clear();mixerSubscribers.clear();
        // decodeAudioData has no abort API. Keep reservations for unsettled native
        // decodes across Restart so a new session cannot overlap unbudgeted PCM.
        decodedBytes=[...decodes].reduce((sum,token)=>sum+token.reserved,0);mixerBufferTime=0;mixerTransform={volume:1,pan:0,leftToLeft:1,leftToRight:0,rightToLeft:0,rightToRight:1};
      }
      changed();
    }
    function dispose(){if(disposed)return;try{reset();}finally{disposed=true;}}
    return Object.freeze({Sound,SoundChannel,SoundTransform,ID3Info,SoundLoaderContext,SoundMixer,LegacySound,releaseLegacyMedia,stopAllLegacySounds,stopAllChannels,timeline,preloadTimeline,hasActiveStreams,syncStreams,registerResources,unregisterResources,captureBus,resumeFromGesture,unlockFromUserInput,setMuted,status,reset,dispose});
  }
  const api=Object.freeze({create});if(typeof module!=='undefined'&&module.exports)module.exports=api;else global.NeoFlashAudio=api;
})(globalThis);
