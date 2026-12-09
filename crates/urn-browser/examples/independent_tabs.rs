// SPDX-License-Identifier: MPL-2.0
//! Native bounded per-tab painter experiment. No migration of an existing
//! shared-painter view. Test with trusted loopback pages only.
#[cfg(windows)]
mod host {
    use std::{error::Error,sync::Arc};
    use raw_window_handle::HasWindowHandle;
    use urn_engine::{EngineConfig,Event,Input,MouseButton,Point,Session,Url,ViewEvent,ViewId,Viewport,start_windowed};
    use winit::{application::ApplicationHandler,dpi::{LogicalSize,PhysicalSize,PhysicalPosition},
        event::{ElementState,MouseButton as NativeButton,WindowEvent},
        event_loop::{ActiveEventLoop,ControlFlow,EventLoop},
        keyboard::{KeyCode,PhysicalKey,ModifiersState},platform::windows::WindowAttributesExtWindows,
        window::{Window,WindowId}};
    type Result<T> = std::result::Result<T,Box<dyn Error>>;
    const TABS:usize=3;

    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    struct Roles { left:usize,right:usize }
    impl Roles {
        fn assign(self,tab:usize,right:bool)->Option<Self>{
            if tab>=TABS{return None;}
            let mut next=self;
            if right {
                if tab==self.left{next.left=self.right;}
                next.right=tab;
            }else{
                if tab==self.right{next.right=self.left;}
                next.left=tab;
            }
            Some(next)
        }
        fn visible(self,tab:usize)->bool{tab==self.left||tab==self.right}
    }

    struct Tab { id:ViewId,window:Arc<Window>,pointer:Point,title:String }
    struct Host {
        // Engine releases its views before native windows.
        engine:Box<dyn Session>,tabs:Vec<Tab>,_base:Arc<Window>,parent:Window,
        roles:Roles,modifiers:ModifiersState,
    }
    fn child(event_loop:&ActiveEventLoop,parent:&Window)->Result<Arc<Window>>{
        let handle=parent.window_handle()?.as_raw();
        let attrs=unsafe{Window::default_attributes().with_title("").with_visible(false)
            .with_decorations(false).with_resizable(false).with_parent_window(Some(handle))};
        Ok(Arc::new(event_loop.create_window(attrs)?))
    }
    impl Host {
        fn start(event_loop:&ActiveEventLoop,origin:&Url)->Result<Self>{
            let parent=event_loop.create_window(Window::default_attributes()
                .with_title("URN independent tab fixture").with_clip_children(true)
                .with_inner_size(LogicalSize::new(1000.,600.)).with_min_inner_size(LogicalSize::new(400.,300.)))?;
            let base=child(event_loop,&parent)?;
            let viewport=Viewport::new(320,240,parent.scale_factor() as f32)?;
            let config=EngineConfig{independent_surface_limit:Some(TABS),..Default::default()};
            let mut engine=Box::new(start_windowed(config,base.clone(),viewport)?);
            let mut tabs=Vec::new();
            for index in 0..TABS{
                let window=child(event_loop,&parent)?;
                let id=engine.create_native_auxiliary(Box::new(window.clone()),viewport)?;
                engine.navigate(id,&origin.join(&format!("tab/{}",index+1))?)?;
                tabs.push(Tab{id,window,pointer:Point{x:0.,y:0.},title:String::new()});
            }
            let mut host=Self{engine,tabs,_base:base,parent,roles:Roles{left:0,right:1},modifiers:ModifiersState::empty()};
            host.layout()?;
            Ok(host)
        }
        fn layout(&mut self)->Result<()>{
            let size=self.parent.inner_size();
            if size.width<20||size.height<20{return Ok(());}
            let gutter=6;let left=(size.width-gutter)/2;let right=size.width-gutter-left;
            let scale=self.parent.scale_factor() as f32;
            // Never navigate, destroy, recreate or assign a different painter.
            // Hide old surfaces first, then show the two selected owned surfaces.
            for (i,tab) in self.tabs.iter().enumerate(){
                if !self.roles.visible(i){
                    self.engine.show_auxiliary(tab.id,false)?;
                    tab.window.set_visible(false);
                }
            }
            for (index,x,width) in [(self.roles.left,0,left),(self.roles.right,left+gutter,right)]{
                let tab=&self.tabs[index];
                tab.window.set_outer_position(PhysicalPosition::new(x as i32,0));
                let _=tab.window.request_inner_size(PhysicalSize::new(width,size.height));
                self.engine.resize(tab.id,Viewport::new(width,size.height,scale)?)?;
                self.engine.show_auxiliary(tab.id,true)?;
                tab.window.set_visible(true);
                tab.window.request_redraw();
            }
            self.title();Ok(())
        }
        fn title(&self){
            let l=&self.tabs[self.roles.left];let r=&self.tabs[self.roles.right];
            self.parent.set_title(&format!("URN independent tabs | Left {}: {} | Right {}: {} | Ctrl+1/2/3 left, Ctrl+Shift+1/2/3 right",
                self.roles.left+1,l.title,self.roles.right+1,r.title));
        }
        fn poll(&mut self)->Result<()>{
            let mut changed=false;
            for event in self.engine.poll(){
                match event{
                    Event::BackendError(error)=>return Err(error.into()),
                    Event::View{id,event}=>{
                        let Some(index)=self.tabs.iter().position(|t|t.id==id)else{continue;};
                        match event{
                            ViewEvent::Crashed=>return Err("fixture renderer crashed".into()),
                            ViewEvent::TitleChanged(Some(title))=>{
                                self.tabs[index].title=title.chars().filter(|c|!c.is_control()).take(40).collect();
                                changed=true;
                            }
                            ViewEvent::FrameReady if self.roles.visible(index)=>self.tabs[index].window.request_redraw(),
                            _=>{}
                        }
                    }
                }
            }
            if changed{self.title();}Ok(())
        }
        fn event(&mut self,id:WindowId,event:WindowEvent)->Result<()>{
            // All keyboard commands are host chrome shortcuts; no arbitrary
            // script evaluation. Pointer events use the actual window owner.
            if let WindowEvent::ModifiersChanged(ref value)=event{self.modifiers=value.state();}
            if let WindowEvent::KeyboardInput{ref event,..}=event{
                if event.state==ElementState::Pressed&&!event.repeat&&self.modifiers.control_key(){
                    let index=match event.physical_key{
                        PhysicalKey::Code(KeyCode::Digit1)=>Some(0),
                        PhysicalKey::Code(KeyCode::Digit2)=>Some(1),
                        PhysicalKey::Code(KeyCode::Digit3)=>Some(2),
                        _=>None
                    };
                    if let Some(index)=index{
                        self.roles=self.roles.assign(index,self.modifiers.shift_key()).expect("valid fixture index");
                        // A layout failure is fatal to this experimental host.
                        self.layout()?;
                    }
                }
                return Ok(());
            }
            if id==self.parent.id(){
                if matches!(event,WindowEvent::Resized(_)|WindowEvent::ScaleFactorChanged{..}){self.layout()?;}
                return Ok(());
            }
            let Some(index)=self.tabs.iter().position(|tab|tab.window.id()==id)else{return Ok(());};
            if !self.roles.visible(index){return Ok(());}
            let tab=&mut self.tabs[index];
            match event{
                WindowEvent::RedrawRequested=>self.engine.present(tab.id)?,
                WindowEvent::Focused(focused)=>self.engine.focus(tab.id,focused)?,
                WindowEvent::CursorMoved{position,..}=>{
                    tab.pointer=Point{x:position.x as f32,y:position.y as f32};
                    self.engine.input(tab.id,Input::PointerMoved(tab.pointer))?;
                }
                WindowEvent::MouseInput{state,button:NativeButton::Left,..}=>{
                    if state==ElementState::Pressed{tab.window.focus_window();self.engine.focus(tab.id,true)?;}
                    self.engine.input(tab.id,Input::PointerButton{point:tab.pointer,button:MouseButton::Left,pressed:state==ElementState::Pressed})?;
                }
                _=>{}
            }
            Ok(())
        }
    }
    struct App{origin:Url,host:Option<Host>,failure:Option<Box<dyn Error>>}
    impl App{
        fn fail(&mut self,event_loop:&ActiveEventLoop,error:Box<dyn Error>){self.failure=Some(error);event_loop.exit();}
    }
    impl ApplicationHandler for App{
        fn resumed(&mut self,event_loop:&ActiveEventLoop){
            if self.host.is_none(){match Host::start(event_loop,&self.origin){Ok(host)=>self.host=Some(host),Err(error)=>self.fail(event_loop,error)}}
        }
        fn window_event(&mut self,event_loop:&ActiveEventLoop,id:WindowId,event:WindowEvent){
            if let Some(host)=self.host.as_mut(){
                if id==host.parent.id()&&matches!(event,WindowEvent::CloseRequested){event_loop.exit();return;}
                if let Err(error)=host.event(id,event){self.fail(event_loop,error);}
            }
        }
        fn about_to_wait(&mut self,event_loop:&ActiveEventLoop){
            if let Some(host)=self.host.as_mut(){if let Err(error)=host.poll(){self.fail(event_loop,error);}}
            event_loop.set_control_flow(ControlFlow::wait_duration(std::time::Duration::from_millis(16)));
        }
    }
    pub fn run()->Result<()>{
        let args:Vec<_>=std::env::args().skip(1).collect();
        if args.len()!=2||args[0]!="--fixture"{return Err("Usage: independent_tabs --fixture http://127.0.0.1:PORT/".into());}
        let origin=Url::parse(&args[1])?;
        if origin.scheme()!="http"||origin.host_str()!=Some("127.0.0.1")||origin.port().is_none()
            ||origin.path()!="/"||origin.query().is_some()||origin.fragment().is_some()
            ||!origin.username().is_empty()||origin.password().is_some(){return Err("Only a trusted loopback fixture origin is supported".into());}
        let mut app=App{origin,host:None,failure:None};
        let event_loop=EventLoop::new()?;event_loop.run_app(&mut app)?;
        if let Some(error)=app.failure{return Err(error);}
        Ok(())
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]
        fn any_background_tab_can_take_either_role_without_duplicate_assignment(){
            for left in 0..TABS{for right in 0..TABS{
                if left==right{continue;}
                for index in 0..TABS{for side in [true,false]{
                    let next=Roles{left,right}.assign(index,side).unwrap();
                    assert_ne!(next.left,next.right);
                    assert_eq!(if side{next.right}else{next.left},index);
                    assert_eq!((0..TABS).filter(|&i|next.visible(i)).count(),2);
                }}
            }}
            assert!(Roles{left:0,right:1}.assign(TABS,false).is_none());
        }
    }
}
#[cfg(windows)]
fn main()->std::process::ExitCode{match host::run(){Ok(())=>std::process::ExitCode::SUCCESS,Err(e)=>{eprintln!("{e}");std::process::ExitCode::FAILURE}}}
#[cfg(not(windows))]
fn main(){eprintln!("Windows fixture only");std::process::exit(1);}
