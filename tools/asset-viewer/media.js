import {Midi} from '@tonejs/midi'
import {OggVorbisDecoder} from '@wasm-audio-decoders/ogg-vorbis'
import {OggOpusDecoder} from 'ogg-opus-decoder'
const el=id=>document.getElementById(id)
const clock=t=>Math.floor(t/60)+':'+String(Math.floor(t%60)).padStart(2,'0')

async function decodeOgg(response){
  const reader=response.body.getReader()
  let decoder,channels=[],samples=0,rate=0,partial=false
  let head=new Uint8Array(0)
  async function append(block){
    if(!block.samplesDecoded)return
    if(!channels.length)channels=block.channelData.map(()=>[])
    if(channels.length!==block.channelData.length||rate&&rate!==block.sampleRate)throw Error('Format changes within this stream')
    rate=block.sampleRate
    const remaining=Math.max(0,Math.floor(96*1024**2/(channels.length*4))-samples)
    const n=Math.min(remaining,block.samplesDecoded)
    channels.forEach((ch,i)=>ch.push(block.channelData[i].slice(0,n)))
    samples+=n;partial=n<block.samplesDecoded
  }
  try{
    for(;;){
      const {value,done}=await reader.read()
      if(done){if(decoder)await append(await decoder.flush());break}
      let bytes=value
      if(!decoder){
        const merged=new Uint8Array(head.length+value.length);merged.set(head);merged.set(value,head.length);head=merged
        if(head.length<64)continue
        const signature=new TextDecoder('latin1').decode(head.subarray(0,512))
        if(signature.includes('OpusHead'))decoder=new OggOpusDecoder()
        else if(signature.includes('vorbis'))decoder=new OggVorbisDecoder()
        else throw Error('Unknown Ogg codec')
        await decoder.ready;bytes=head;head=new Uint8Array()
      }
      for(let p=0;p<bytes.length&&!partial;p+=16384)await append(await decoder.decode(bytes.subarray(p,p+16384)))
      if(partial){await reader.cancel();break}
    }
  }finally{decoder?.free()}
  if(!samples||!rate)throw Error('Empty audio')
  return {channels,samples,rate,partial}
}

window.showMedia=async function(path){
  const canvas=el('score'),g=canvas.getContext('2d')
  try{
    const url=new URL('../files/'+path.split('/').map(encodeURIComponent).join('/'),location.href)
    const res=await fetch(url);if(!res.ok)throw Error('File unavailable')
    let notes=[],midi=null,pcm=null,buffer=null,duration=0,shape=[]
    if(/\.midi?$/i.test(path)){
      midi=new Midi(await res.arrayBuffer())
      notes=midi.tracks.flatMap((t,i)=>t.notes.map(n=>({t:n.time,d:n.duration,k:n.midi,v:n.velocity,track:i}))).sort((a,b)=>a.t-b.t)
      duration=midi.duration
      if(!notes.length||!Number.isFinite(duration)||duration<=0)throw Error('No playable MIDI notes')
      el('label').textContent='Synthesized MIDI preview · '+midi.tracks.length+' tracks · '+notes.length+' notes'
    }else{
      pcm=await decodeOgg(res);duration=pcm.samples/pcm.rate
      el('label').textContent=(pcm.partial?'Audio excerpt':'Audio')+' · '+pcm.channels.length+' channels · '+pcm.rate+' Hz'
      for(const chunk of pcm.channels[0]){for(let i=0;i<chunk.length;i+=1024){let peak=0;for(let j=i;j<Math.min(i+1024,chunk.length);j+=4)peak=Math.max(peak,Math.abs(chunk[j]));shape.push(peak)}}
    }
    const seek=el('seek'),play=el('play')
    let ctx,source,voices=[],position=0,start=0,timer,active=false,index=0
    function stop(){
      if(!active)return
      position=Math.min(duration,ctx.currentTime-start);active=false;clearInterval(timer)
      if(source){try{source.stop()}catch{}source=null}
      for(const v of voices){try{v.stop()}catch{}}voices=[];play.textContent='Play'
    }
    function schedule(){
      const now=ctx.currentTime,until=now-start+.18
      while(index<notes.length&&notes[index].t<=until){
        const n=notes[index++],end=start+n.t+n.d
        if(end<=now||voices.length>=64)continue
        const at=Math.max(now,start+n.t),oscillator=ctx.createOscillator(),amp=ctx.createGain()
        oscillator.type='triangle';oscillator.frequency.value=440*Math.pow(2,(n.k-69)/12)
        amp.gain.setValueAtTime(.0001,at);amp.gain.linearRampToValueAtTime(.12*n.v+.001,Math.min(end,at+.012));amp.gain.exponentialRampToValueAtTime(.0001,end+.04)
        oscillator.connect(amp).connect(ctx.destination);voices.push(oscillator)
        oscillator.onended=()=>{voices=voices.filter(x=>x!==oscillator);amp.disconnect();oscillator.disconnect()}
        oscillator.start(at);oscillator.stop(end+.05)
      }
    }
    async function begin(){
      if(!ctx)ctx=new AudioContext()
      await ctx.resume();if(position>=duration-.01)position=0
      start=ctx.currentTime-position;active=true;play.textContent='Pause'
      if(midi){index=notes.findIndex(n=>n.t+n.d>=position);if(index<0)index=notes.length;schedule();timer=setInterval(schedule,85)}
      else{
        if(!buffer){buffer=ctx.createBuffer(pcm.channels.length,pcm.samples,pcm.rate)
          pcm.channels.forEach((chunks,ch)=>{let off=0;for(const chunk of chunks){buffer.copyToChannel(chunk,ch,off);off+=chunk.length}});pcm.channels=[]}
        source=ctx.createBufferSource();source.buffer=buffer;source.connect(ctx.destination);source.start(0,position)
      }
    }
    const render=()=>{
      if(active)position=Math.min(duration,Math.max(0,ctx.currentTime-start))
      if(active&&position>=duration)stop()
      seek.value=String(position);el('time').textContent=clock(position)+' / '+clock(duration)
      const w=canvas.width,h=canvas.height
      g.fillStyle='#192329';g.fillRect(0,0,w,h)
      if(midi){g.fillStyle='#80d6bd';for(const n of notes){g.fillRect(n.t/duration*w,(127-n.k)/128*h,Math.max(2,n.d/duration*w),Math.max(2,h/96))}}
      else{g.fillStyle='#80d6bd';for(let i=0;i<w;i++){const v=shape[Math.min(shape.length-1,Math.floor(i/w*shape.length))]||0;g.fillRect(i,(1-v)*h/2,1,Math.max(1,v*h))}}
      g.fillStyle='#ffe3a6';g.fillRect(position/duration*w,0,2,h)
    }
    seek.max=String(duration);seek.step=String(Math.max(.001,duration/2048))
    seek.oninput=()=>{const t=Number(seek.value),resume=active;stop();position=t;if(resume)begin();render()}
    play.onclick=()=>{if(active)stop();else begin();render()}
    setInterval(render,120);render()
    el('controls').hidden=false;el('status').hidden=true
    document.body.dataset.ready='true';document.body.dataset.duration=String(duration)
    addEventListener('pagehide',()=>{stop();ctx?.close()},{once:true})
  }catch(e){
    el('status').textContent='Playback unavailable for this encoding. File details and the original are available below.'
    document.body.dataset.ready='error'
  }
}

