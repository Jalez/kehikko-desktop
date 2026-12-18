use cef::{rc::Rc, *};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
pub static READY: AtomicBool = AtomicBool::new(false);
pub static LIVE: AtomicUsize = AtomicUsize::new(0);
pub type Size = Arc<Mutex<(i32, i32, f32)>>;
#[derive(Clone)]
pub struct C3App;

wrap_app! {
    pub struct AppBuilder {
        app: C3App,
    }

    impl App {
        fn on_before_command_line_processing(&self, _process_type: Option<&CefStringUtf16>, command_line: Option<&mut CommandLine>) {
            let Some(command_line) = command_line else { return };
            command_line.append_switch(Some(&"no-startup-window".into()));
            command_line.append_switch(Some(&"noerrdialogs".into()));
            command_line.append_switch(Some(&"hide-crash-restore-bubble".into()));
            command_line.append_switch(Some(&"use-mock-keychain".into()));
            // The browser is windowless. Only the host knows when WebKit
            // covers its layer and signals that with was_hidden.
            command_line.append_switch(Some(&"disable-backgrounding-occluded-windows".into()));
            command_line.append_switch(Some(&"disable-renderer-backgrounding".into()));
            command_line.append_switch_with_value(Some(&"force-color-profile".into()), Some(&"srgb".into()));
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ProcessBuilder::new(C3Process))
        }
    }
}

pub fn app() -> App {
    AppBuilder::new(C3App)
}

#[derive(Clone)]
pub struct C3Process;

wrap_browser_process_handler! {
    pub struct ProcessBuilder {
        handler: C3Process,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            READY.store(true, Ordering::Relaxed);
        }

        /// CEF says when it next needs the UI thread: the loop sleeps until then.
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            super::schedule(delay_ms);
        }
    }
}

#[derive(Clone)]
pub struct C3Render {
    id: String,
    size: Size,
}

wrap_render_handler! {
    pub struct RenderBuilder {
        handler: C3Render,
    }

    impl RenderHandler {
        fn start_dragging(&self,_browser:Option<&mut Browser>,data:Option<&mut DragData>,ops:DragOperationsMask,x:i32,y:i32)->i32 {
            data.and_then(|data|super::drag::begin(&self.handler.id,data,ops,x,y)).is_some() as i32
        }

        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                rect.width = self.handler.size.lock().unwrap().0;
                rect.height = self.handler.size.lock().unwrap().1;
            }
        }

        fn screen_info(&self, _browser: Option<&mut Browser>, screen_info: Option<&mut ScreenInfo>) -> ::std::os::raw::c_int {
            if let Some(screen_info) = screen_info {
                screen_info.device_scale_factor = self.handler.size.lock().unwrap().2;
                return 1;
            }
            0
        }

        fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, type_: PaintElementType, _dirty_rects: Option<&[Rect]>, info: Option<&AcceleratedPaintInfo>) {
            let Some(info) = info else { return };
            if type_ == PaintElementType::default() {

                #[cfg(feature = "native-bench")]
                super::trace::event("paint");
                super::present(&self.handler.id,info.shared_texture_io_surface);
            }
        }


    }
}

wrap_life_span_handler! {
    pub struct Life {}
    impl LifeSpanHandler {
        fn on_before_popup(&self, _browser:Option<&mut Browser>,_frame:Option<&mut Frame>,
            _popup_id:i32,_url:Option<&CefString>,_name:Option<&CefString>,
            _disposition:WindowOpenDisposition,_gesture:i32,_features:Option<&PopupFeatures>,
            _info:Option<&mut WindowInfo>,_client:Option<&mut Option<Client>>,
            _settings:Option<&mut BrowserSettings>,_extra:Option<&mut Option<DictionaryValue>>,
            _no_js:Option<&mut i32>)->i32 {1}

        fn on_before_close(&self, _browser:Option<&mut Browser>) {
            LIVE.fetch_sub(1,Ordering::Relaxed);
        }
    }
}

wrap_client! {
    pub struct ClientBuilder {
        render_handler: RenderHandler,
        id:String,
    }

    impl Client {
        fn context_menu_handler(&self)->Option<ContextMenuHandler>{Some(Menu::new(self.id.clone()))}
        fn life_span_handler(&self)->Option<LifeSpanHandler>{Some(Life::new())}
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render_handler.clone())
        }
    }
}

/// The off-screen browser: shared textures, CEF's own frame clock (no begin frames sent from here).
pub fn create_browser(id: String, size: Size) -> Option<Browser> {
    let window_info = WindowInfo {
        windowless_rendering_enabled: 1,
        shared_texture_enabled: 1,
        external_begin_frame_enabled: 0,
        ..Default::default()
    };
    let settings = BrowserSettings {
        // Limit compositor work upstream of IOSurface delivery. At 40 fps
        // two nominal frame intervals fit the 50 ms scroll stall threshold.
        // Input dispatch and the external message pump remain uncapped.
        windowless_frame_rate: super::scroll::BASE_FPS,
        ..Default::default()
    };
    let mut client = ClientBuilder::new(
        RenderBuilder::new(C3Render {
            size,
            id: id.clone(),
        }),
        id,
    );
    // A module must not inherit another surface's cookies or local storage.
    let mut context =
        request_context_create_context(Some(&RequestContextSettings::default()), None)?;
    browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&"about:blank".into()),
        Some(&settings),
        None,
        Some(&mut context),
    )
}

wrap_context_menu_handler! {
    pub struct Menu { id:String, }
    impl ContextMenuHandler {
        fn run_context_menu(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,
            params:Option<&mut ContextMenuParams>,model:Option<&mut MenuModel>,
            callback:Option<&mut RunContextMenuCallback>)->i32 {
            let (Some(p),Some(m),Some(cb))=(params,model,callback) else{return 0};
            let mut items=Vec::new();
            for index in 0..m.count(){
                let label=CefString::from(&m.label_at(index)).to_string();
                items.push((m.command_id_at(index),label,m.is_enabled_at(index)!=0));
            }
            match super::layer::menu(&self.id, p.xcoord(),p.ycoord(),items) {
                Some(command)=>cb.cont(command,EventFlags::default()),
                None=>cb.cancel(),
            }
            1
        }
    }
}
