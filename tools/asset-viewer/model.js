import * as THREE from 'three'
import {OrbitControls} from 'three/addons/controls/OrbitControls.js'
import {GLTFLoader} from 'three/addons/loaders/GLTFLoader.js'
import {FBXLoader} from 'three/addons/loaders/FBXLoader.js'
import {OBJLoader} from 'three/addons/loaders/OBJLoader.js'
import {MTLLoader} from 'three/addons/loaders/MTLLoader.js'
import {STLLoader} from 'three/addons/loaders/STLLoader.js'
import {PLYLoader} from 'three/addons/loaders/PLYLoader.js'
import {ColladaLoader} from 'three/addons/loaders/ColladaLoader.js'
import {ThreeMFLoader} from 'three/addons/loaders/3MFLoader.js'
import {TDSLoader} from 'three/addons/loaders/TDSLoader.js'
import {TGALoader} from 'three/addons/loaders/TGALoader.js'
import {DRACOLoader} from 'three/addons/loaders/DRACOLoader.js'
import {MeshoptDecoder} from 'three/addons/libs/meshopt_decoder.module.js'

const el=id=>document.getElementById(id)
window.showModel=async function(path){
  const status=el('status'), stage=el('stage')
  const directory=new URL('../files/',location.href)
  const url=new URL(path.split('/').map(encodeURIComponent).join('/'),directory)
  const extension=path.split('.').pop().toLowerCase()
  const manager=new THREE.LoadingManager()
  manager.setURLModifier(value=>{
    if(value.startsWith('blob:')||value.startsWith('data:'))return value
    const next=new URL(value,url)
    if(next.protocol===url.protocol&&next.host===url.host&&(next.pathname.startsWith('/files/')||next.pathname.startsWith('/viewer/draco/')))return next.href
    throw Error('The model references an external file.')
  })
  manager.addHandler(/\.tga(?:$|\?)/i,new TGALoader(manager))
  const draco=new DRACOLoader(manager).setDecoderPath(new URL('./draco/',location.href).href)
  try{
    let model,animations=[]
    if(['gltf','glb'].includes(extension)){
      const asset=await new GLTFLoader(manager).setMeshoptDecoder(MeshoptDecoder).setDRACOLoader(draco).loadAsync(url.href)
      model=asset.scene;animations=asset.animations
    }else if(extension==='fbx'){model=await new FBXLoader(manager).loadAsync(url.href);animations=model.animations}
    else if(extension==='obj'){
      const text=await new THREE.FileLoader(manager).loadAsync(url.href)
      const loader=new OBJLoader(manager)
      const match=/^mtllib\s+(.+)$/m.exec(text)
      if(match){
        try{const materials=await new MTLLoader(manager).loadAsync(new URL(match[1].trim(),url).href);materials.preload();loader.setMaterials(materials)}
        catch{el('note').textContent='Material library unavailable. Showing the mesh.'}
      }
      model=loader.parse(text)
    }else if(extension==='dae'){const asset=await new ColladaLoader(manager).loadAsync(url.href);model=asset.scene;animations=model.animations}
    else if(extension==='3mf'){model=await new ThreeMFLoader(manager).loadAsync(url.href)}
    else if(extension==='3ds'){model=await new TDSLoader(manager).loadAsync(url.href)}
    else {
      const geometry=await (extension==='stl'?new STLLoader(manager):new PLYLoader(manager)).loadAsync(url.href)
      const hasColor=!!geometry.getAttribute('color')
      if(extension==='ply'&&!geometry.index&&!geometry.getAttribute('normal')){
        geometry.computeBoundingSphere()
        model=new THREE.Points(geometry,new THREE.PointsMaterial({size:Math.max(0.0001,geometry.boundingSphere.radius/230),vertexColors:hasColor,color:hasColor?0xffffff:0xbbcddb}))
      } else {
        if(!geometry.getAttribute('normal'))geometry.computeVertexNormals()
        model=new THREE.Mesh(geometry,new THREE.MeshStandardMaterial({color:hasColor?0xffffff:0xa1bccd,vertexColors:hasColor,side:THREE.DoubleSide,roughness:0.72}))
      }
    }
    const renderer=new THREE.WebGLRenderer({antialias:true,alpha:false,preserveDrawingBuffer:true})
    renderer.setPixelRatio(Math.min(devicePixelRatio,2));renderer.setClearColor(0x1a2026)
    stage.append(renderer.domElement)
    const scene=new THREE.Scene(), camera=new THREE.PerspectiveCamera(42,1,.01,10000)
    const controls=new OrbitControls(camera,renderer.domElement)
    controls.enableDamping=true
    scene.add(model,new THREE.HemisphereLight(0xffffff,0x737b90,2.1))
    const sun=new THREE.DirectionalLight(0xffffff,2.7);sun.position.set(3,5,4);scene.add(sun)
    const box=new THREE.Box3().setFromObject(model),center=new THREE.Vector3(),extent=new THREE.Vector3()
    if(box.isEmpty()){
      const bones=[];model.traverse(o=>{if(o.isBone)bones.push(o)})
      if(!bones.length)throw Error('This file contains no displayable geometry.')
      for(const bone of bones)box.expandByPoint(bone.getWorldPosition(new THREE.Vector3()))
      scene.add(new THREE.SkeletonHelper(model))
    }
    box.getCenter(center);box.getSize(extent)
    const radius=Math.max(extent.length()/2,.001)
    camera.near=Math.max(radius/2000,.00001);camera.far=radius*500
    const fit=()=>{controls.target.copy(center);camera.position.copy(center).addScaledVector(new THREE.Vector3(1,.65,1).normalize(),radius*3.3);controls.update()}
    fit();el('reset').onclick=fit
    const resize=()=>{const w=stage.clientWidth,h=stage.clientHeight;renderer.setSize(w,h);camera.aspect=w/Math.max(h,1);camera.updateProjectionMatrix()}
    new ResizeObserver(resize).observe(stage);resize()
    const mixer=new THREE.AnimationMixer(model), selector=el('clips'),play=el('play')
    let running=true
    if(animations.length){
      for(const [n,clip] of animations.entries())selector.add(new Option(clip.name||'Animation '+(n+1),n))
      const select=()=>{mixer.stopAllAction();mixer.clipAction(animations[Number(selector.value)]).reset().play()}
      select();selector.onchange=select;el('animation').hidden=false
      play.onclick=()=>{running=!running;play.textContent=running?'Pause':'Play'}
    }
    let last=0
    renderer.setAnimationLoop(now=>{if(running&&last)mixer.update(Math.min((now-last)/1000,.1));last=now;controls.update();renderer.render(scene,camera)})
    el('reset').hidden=false;status.hidden=true
    document.body.dataset.ready='true'
  } catch(error) {
    status.textContent='Interactive preview unavailable for this file. Use File details or Share to open the original.'
    document.body.dataset.ready='error'
  } finally {draco.dispose()}
}

