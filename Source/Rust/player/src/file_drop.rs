use tauri::Emitter;
use windows::{core::{Ref,Result,implement},Win32::{Foundation::{HWND,POINTL},System::{Com::{IDataObject,CoTaskMemFree},Ole::{IDropTarget,IDropTarget_Impl,DROPEFFECT,DROPEFFECT_COPY,DROPEFFECT_NONE,RegisterDragDrop},SystemServices::MODIFIERKEYS_FLAGS},UI::Shell::{SHCreateShellItemArrayFromDataObject,IShellItemArray,SIGDN_FILESYSPATH}}};

#[implement(IDropTarget)]
struct VideoTarget(tauri::WebviewWindow);
impl IDropTarget_Impl for VideoTarget_Impl{
 fn DragEnter(&self,_:Ref<'_,IDataObject>,_:MODIFIERKEYS_FLAGS,_:&POINTL,effect:*mut DROPEFFECT)->Result<()>{
 unsafe{(*effect).0 &= DROPEFFECT_COPY.0}; Ok(())
 }
 fn DragOver(&self,_:MODIFIERKEYS_FLAGS,_:&POINTL,effect:*mut DROPEFFECT)->Result<()>{
 unsafe{(*effect).0 &= DROPEFFECT_COPY.0}; Ok(())
 }
 fn DragLeave(&self)->Result<()>{Ok(())}
 fn Drop(&self,obj:Ref<'_,IDataObject>,_:MODIFIERKEYS_FLAGS,_:&POINTL,effect:*mut DROPEFFECT)->Result<()>{
 unsafe{
 *effect=DROPEFFECT_NONE;
 let Some(data)=obj.as_ref() else{return Ok(())};
 let items:IShellItemArray=SHCreateShellItemArrayFromDataObject(data)?;
 let ptr=items.GetItemAt(0)?.GetDisplayName(SIGDN_FILESYSPATH)?;
 let path=ptr.to_string();
 CoTaskMemFree(Some(ptr.0.cast()));
 if let Ok(file)=path{
 if std::path::Path::new(&file).is_file()&&self.0.emit("video-file-drop",file).is_ok(){*effect=DROPEFFECT_COPY;}
 }
 }
 Ok(())
 }
}
pub fn register(child:HWND,w:tauri::WebviewWindow)->Result<()>{
 let target:IDropTarget=VideoTarget(w).into();
 unsafe{RegisterDragDrop(child,&target)}
}