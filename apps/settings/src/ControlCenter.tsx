import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState, type CSSProperties } from "react";
import "./controls.css";

const paths = {
  wifi: "M2 8a15 15 0 0 1 20 0M5 12a10 10 0 0 1 14 0M8.5 16a5 5 0 0 1 7 0M12 20h.01",
  bt: "M5 6l13 11-7 5V2l7 5L5 18",
  hotspot: "M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14M8 8a6 6 0 0 0 0 8M16 8a6 6 0 0 1 0 8M12 12h.01M12 16v5",
  airplane: "M10.5 9V4a1.5 2 0 0 1 3 0v5L22 14v2l-8.5-3v5L16 20v1l-4-1-4 1v-1l2.5-2v-5L2 16v-2z",
  sound: "M3 9h4l5-4v14l-5-4H3zM16 8a6 6 0 0 1 0 8M19 5a10 10 0 0 1 0 14",
  mute: "M3 9h4l5-4v14l-5-4H3zM16 10l5 5m0-5-5 5",
  brightness: "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0M12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M20 4l-1.5 1.5m-13 13L4 20",
  display: "M3 4h18v13H3zM12 17v3m-4 0h8",
  mic:"M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0zM5 11v1a7 7 0 0 0 14 0v-1M12 19v3M9 22h6",
  check:"M4 12l5 5L20 6",
  back:"M20 12H4m7-7-7 7 7 7",
  output: "M3 14v-2a9 9 0 0 1 18 0v2M3 13h4v7H5a2 2 0 0 1-2-2zM21 13h-4v7h2a2 2 0 0 0 2-2z",
  settings: "M3 7h3m4 0h11M3 17h11m4 0h3M10 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M18 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0",
  next: "M9 6l6 6-6 6",
};
type Icon = keyof typeof paths;
function Glyph({name}:{name:Icon}) {
  return <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]}/></svg>;
}
type Flow="outputs"|"inputs";
type Devices={current:string|null;items:{id:string;name:string}[]};
const devices=(action:Flow,device?:string)=>invoke<Devices>("control_action",{action,device});
type Audio = {level:number; muted:boolean; name:string|null};
const run = <T,>(action:string,value?:number) => invoke<T>("control_action",{action,value});
const panel = getCurrentWindow();
const hide = () => void panel.hide();

export function Controls(){
  const [ru,setRu]=useState(navigator.language.startsWith("ru"));
  const t=(r:string,e:string)=>ru?r:e;
  const [network,setNetwork]=useState("");
  const [audio,setAudio]=useState<Audio>();
  const [light,setLight]=useState<number>();
  const [radios,setRadios]=useState<Partial<Record<"wifi"|"bt",boolean>>>({});
  const [notice,setNotice]=useState("");
  const [busy,setBusy]=useState("");
  const pending=useRef(new Map<string,number>());
  const running=useRef(new Set<string>());
  const epoch=useRef(0);
  const revisions=useRef({sound:0,brightness:0});
  const [lists,setLists]=useState<Partial<Record<Flow,Devices>>>({});
  const [picker,setPicker]=useState<Flow>();
  const [switching,setSwitching]=useState(false);
  const [error,setError]=useState("");
  const seq=useRef({outputs:0,inputs:0});
  const label=(key:Flow)=>key==="outputs"?t("Вывод звука","Sound output"):t("Микрофон","Microphone");
  function readDevices(key:Flow){
    const id=++seq.current[key];
    void devices(key).then(list=>{
      if(seq.current[key]===id)setLists(old=>({...old,[key]:list}));
    }).catch(()=>{if(seq.current[key]===id)setError(t("Не удалось получить устройства","Devices unavailable"))});
  }
  function back(key:Flow){
    setPicker(undefined);
    requestAnimationFrame(()=>document.getElementById(key)?.focus());
  }
  useEffect(()=>{
    if(!picker)return;
    const key=picker;
    const escape=(e:KeyboardEvent)=>{if(e.key==="Escape"){e.stopImmediatePropagation();back(key)}};
    window.addEventListener("keydown",escape,true);
    const timer=switching?undefined:window.setInterval(()=>{if(document.hasFocus())readDevices(key)},2500);
    return ()=>{window.removeEventListener("keydown",escape,true);window.clearInterval(timer)};
  },[picker,switching]);
  async function choose(key:Flow,id:string){
    if(switching || running.current.has("sound"))return;
    setSwitching(true);
    setError("");
    ++seq.current[key];
    try{
      const list=await devices(key,id);
      setLists(old=>({...old,[key]:list}));
      if(key==="outputs"){
        ++revisions.current.sound;
        await run<Audio>("sound").then(updateAudio).catch(()=>setAudio(undefined));
      }
      back(key);
    }catch{
      setError(t("Не удалось переключить устройство","Could not switch device"));
      readDevices(key);
    }finally{setSwitching(false)}
  }
  function updateAudio(a:Audio) {
    setAudio(prev=>({...a,name:a.name??prev?.name??null}));
  }
  useEffect(()=>{
    const refresh=()=>{
      const id=++epoch.current;
      const {sound,brightness}=revisions.current;
      setNotice("");
      setPicker(undefined);
      setError("");
      readDevices("inputs");
      readDevices("outputs");
      void invoke<{language:string}>("get_config").then(c=>setRu(c.language==="ru" || c.language==="auto" && navigator.language.startsWith("ru"))).catch(()=>{});
      void run<string>("network").then(n=>{if(id===epoch.current)setNetwork(n)}).catch(()=>{});
      void run<Audio>("sound").then(a=>{
        if(id===epoch.current && sound===revisions.current.sound) updateAudio(a);
      }).catch(()=>{if(id===epoch.current)setAudio(undefined)});
      void run<number>("brightness").then(b=>{
        if(id===epoch.current && brightness===revisions.current.brightness)setLight(b);
      }).catch(()=>{if(id===epoch.current)setLight(undefined)});
      for(const key of ["wifi","bt"] as const) void run<boolean>(key).catch(()=>undefined)
        .then(v=>{if(id===epoch.current)setRadios(old=>({...old,[key]:v}))});
    };
    const escape=(e:KeyboardEvent)=>{if(e.key==="Escape")hide()};
    refresh();
    const closePicker=()=>setPicker(undefined);
    window.addEventListener("blur",closePicker);
    window.addEventListener("focus",refresh);
    window.addEventListener("keydown",escape);
    return ()=>{++epoch.current;window.removeEventListener("blur",closePicker);window.removeEventListener("focus",refresh);window.removeEventListener("keydown",escape)};
  },[]);
  async function open(page:string){
    try{await run(page);hide()}catch{setNotice(t("Не удалось открыть параметры","Could not open settings"))}
  }
  // Only the latest drag position waits behind a slow monitor command.
  async function adjust(key:"sound"|"brightness",v:number){
    revisions.current[key]++;
    setNotice("");
    if(key==="sound")setAudio(old=>old&&{...old,level:v,muted:v===0&&old.muted});
    else setLight(v);
    pending.current.set(key,v);
    if(running.current.has(key))return;
    running.current.add(key);
    try{
      while(pending.current.has(key)){
        const next=pending.current.get(key)!;
        pending.current.delete(key);
        const result=await run<Audio|number>(key,next);
        if(!pending.current.has(key)){
          if(typeof result==="number")setLight(result);
          else updateAudio(result);
        }
      }
    }catch{
      pending.current.delete(key);
      if(key==="sound")setAudio(undefined);else setLight(undefined);
      setNotice(t("Не удалось изменить значение","Could not change value"));
    }finally{running.current.delete(key)}
  }
  async function switchRadio(key:"wifi"|"bt"){
    const state=radios[key];
    if(state===undefined)return open(key+"-page");
    setBusy(key);
    try{
      const on=await run<boolean>(key,state?0:1);
      setRadios(old=>({...old,[key]:on}));
      setNetwork(await run<string>("network"));
    }catch{await open(key+"-page")}finally{setBusy("")}
  }
  function tile(key:"wifi"|"bt"|"hotspot"|"airplane",title:string){
    const radio=key==="wifi"||key==="bt";
    const state=radio?radios[key]:undefined;
    const detail=state===undefined?t("Параметры","Settings"):state?t("Включено","On"):t("Выключено","Off");
    return <div className="cc-tile" data-on={!!state}>
      <button disabled={busy===key} aria-pressed={state} onClick={()=>radio?switchRadio(key):open(key)}>
        <i><Glyph name={key}/></i><span>{title}<small>{busy===key?"…":detail}</small></span>
      </button>
      {radio && state!==undefined?<button title={title+" · "+t("Параметры","Settings")} onClick={()=>open(key+"-page")}><Glyph name="next"/></button>:<Glyph name="next"/>}
    </div>
  }
  function slider(key:"sound"|"brightness",title:string,value?:number){
    const mute=key==="sound"&&audio?.muted;
    const button=key==="brightness"?t("Экран","Display"):mute?t("Включить звук","Unmute"):t("Выключить звук","Mute");
    return <div className="cc-slider">
      <button title={button} aria-label={button} onClick={()=>{
        if(key==="brightness")return open("display");
        if(!audio){setError("");readDevices("outputs");setPicker("outputs");return;}
        if(running.current.has("sound"))return;
        revisions.current.sound++;
        void run<Audio>("mute").then(updateAudio).catch(()=>open("output"));
      }}><Glyph name={mute?"mute":key}/></button>
      <label>{title}<input type="range" aria-label={title} min="0" max="100" disabled={value===undefined}
        style={{"--fill":(value??0)+"%"} as CSSProperties} value={value??0}
        onChange={e=>void adjust(key,e.target.valueAsNumber)}/></label>
      <output>{value===undefined?"—":value+"%"}</output>
    </div>
  }
  function deviceRow(key:Flow){
    const list=lists[key];
    const name=list?.items.find(item=>item.id===list.current)?.name ?? (key==="outputs"?audio?.name:null);
    return <button key={key} id={key} title={name??label(key)} disabled={switching}
      onClick={()=>{setError("");readDevices(key);setPicker(key)}}>
      <Glyph name={key==="outputs"?"output":"mic"}/>
      <span><small>{label(key)}</small>{name||t("Выбрать устройство","Select device")}</span>
      <Glyph name="next"/>
    </button>
  }
  if(picker){
    const list=lists[picker];
    return <main className="cc cc-picker" lang={ru?"ru":"en"}>
      <header><button autoFocus title={t("Назад","Back")} onClick={()=>back(picker)}><Glyph name="back"/></button>
      <h1>{label(picker)}</h1></header>
      <div className="cc-hint">{t("Устройство Windows по умолчанию","Default Windows device")}</div>
      <div className="cc-list">
        {list?.items.map(item=><button key={item.id} disabled={switching} aria-pressed={list.current===item.id}
          onClick={()=>void choose(picker,item.id)}>
          <Glyph name={picker==="inputs"?"mic":"output"}/>
          <span>{item.name}</span>{list.current===item.id&&<Glyph name="check"/>}
        </button>)}
        {!list?.items.length&&!error&&<p>{list?t("Нет доступных устройств","No devices available"):"…"}</p>}
      </div>
      {error&&<div role="alert">{error}</div>}
    </main>
  }
  return <main className="cc" lang={ru?"ru":"en"}>
    <header><h1>{t("Центр управления","Control center")}</h1>
      <button className="cc-network" onClick={()=>open("internet")}>{network==="offline"?t("Нет сети","Offline"):network}</button>
      <button title={t("Параметры Windows","Windows Settings")} onClick={()=>open("windows")}><Glyph name="settings"/></button>
    </header>
    <section>{tile("wifi","Wi-Fi")}{tile("bt","Bluetooth")}{tile("hotspot",t("Точка доступа","Hotspot"))}{tile("airplane",t("В самолёте","Airplane mode"))}</section>
    <article>{slider("sound",t("Громкость","Volume"),audio?.level)}{slider("brightness",t("Яркость","Brightness"),light)}</article>
    <footer className="cc-devices">{deviceRow("outputs")}{deviceRow("inputs")}</footer>
    <button className="cc-native" onClick={()=>open("native")}>{notice||t("Быстрые настройки Windows","Windows quick settings")}<Glyph name="next"/></button>
  </main>
}
