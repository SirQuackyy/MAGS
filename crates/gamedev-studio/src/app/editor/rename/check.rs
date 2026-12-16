//! Operate only on the selected known twin of an explicitly marked North Pier lab.
//! No input is sent to the OS. Never retry an input when waiting for the bridge.
use super::*;
use gpui::{AppContext, EntityInputHandler, Keystroke};

const BEFORE: &str = "Pier Lantern";
const AFTER: &str = "North Signal 灯";
impl StudioApp {
    pub(in crate::app::editor) fn check_object_rename(&mut self, cx: &mut Context<Self>) {
        let Some(lab) = self.editor.lab.as_ref() else {
            return;
        };
        let Some(id) = std::env::var("MAGS_RENAME_LAB_ID").ok() else {
            return;
        };
        let Some(epoch) = std::env::var("MAGS_RENAME_LAB_EPOCH").ok() else {
            return;
        };
        if self.backend.studio().is_some()
            || !lab.join(".mags-disposable").is_file()
            || !id.starts_with("GlobalObjectId_")
            || epoch.is_empty()
            || !lab.join("Assets/North Pier.unity").is_file()
            || std::fs::read_to_string(lab.join("Library/rename-fixture")).ok()
                != Some(format!("{epoch}\n{id}"))
            || studio_core::config::studio_config_dir()
                != Some(lab.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this,cx|{
            let steps=["ctrl-1","f2","ctrl-4","f2","replace","escape","f2","replace","enter","ctrl-z","ctrl-shift-z","finish"];
            for (i,step) in steps.into_iter().enumerate(){
                let mut observed=None;
                for _ in 0..100 {
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                    observed=this.update(cx,|s,cx|{
                        let e=&s.editor;
                        let target=e.rename_target()?;
                        if s.backend.studio().is_some() || target.id!=id || target.epoch!=epoch
                            || target.scene!="Assets/North Pier.unity" || target.name!=if i==9||i==11{AFTER}else{BEFORE}
                            || e.state["selection"]["prefab"]!=true || e.drag.is_some() || e.capture {return None}
                        let input=e.rename.as_ref().map(|d|d.input.clone());
                        if input.is_some()!=matches!(i,4|5|7|8){return None}
                        if i>=3 && e.panel!=Panel::Hierarchy || (i==1||i==2) && e.panel!=Panel::Scene {return None}
                        let text=input.as_ref().map(|field|field.read(cx).text.clone());
                        if matches!(i,5|8) && text.as_deref()!=Some(AFTER){return None}
                        let report=json!({"step":step,"i":i,"name":target.name,"revision":target.revision,"tree":target.tree,
                            "dirty":e.state["dirty"],"editor":input.is_some(),"text":text,"panel":format!("{:?}",e.panel)});
                        Some((e.windows.main?,input,report))
                    }).ok().flatten();
                    if observed.is_some(){break;}
                }
                let Some((handle,input,report))=observed else {
                    let _=this.update(cx,|s,_|println!("MAGS_RENAME_STOP {step} {:?} {}",s.editor.panel,s.editor.message));
                    break;
                };
                println!("MAGS_RENAME {report}");
                if step=="finish"{break;}
                let result=cx.update_window(handle,|_,w,cx|{
                    if let Some(input)=input.as_ref(){
                        if !input.read(cx).focus_handle().is_focused(w){return false}
                    }
                    if step=="replace" {
                        let Some(field)=input else{return false};
                        field.update(cx,|p,cx|p.replace_text_in_range(None,AFTER,w,cx));
                    } else {
                        w.dispatch_keystroke(Keystroke::parse(step).unwrap(),cx);
                    }
                    true
                });
                if !matches!(result,Ok(true)){break;}
                cx.background_executor().timer(Duration::from_millis(350)).await;
            }
            cx.update(|cx|cx.quit());
        }));
    }
}
