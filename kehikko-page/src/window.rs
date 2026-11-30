//! The window and its web view: AppKit and WebKit, and nothing else.
//!
//! The order is the safety of it. The rule list is compiled first; the configuration is made
//! with every protection and read back; only then is there a web view, and its own configuration
//! is read back too; only then is the page asked for; the answer is checked on arrival, headers
//! included; and the window is shown when the page is in it. Anything that does not hold on the
//! way ends the process (`finish`), with nothing on the screen.

use crate::decide::{self, Answer, Navigation, Protection};
use crate::end::{finish, End, SCRATCH};
use crate::message::Message;
use crate::{end, policy, title, watch};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSBackingStoreType, NSDragOperation, NSDraggingDestination,
    NSDraggingInfo, NSEvent, NSMenu, NSMenuItem, NSPasteboardType,
    NSUserInterfaceItemIdentification, NSWindow, NSWindowCollectionBehavior, NSWindowDelegate,
    NSWindowStyleMask, NSWindowTabbingMode,
};
use objc2_foundation::{
    ns_string, NSArray, NSData, NSDictionary, NSError, NSHTTPURLResponse, NSNotification, NSNumber,
    NSOperatingSystemVersion, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSURLRequest,
    NSUserDefaults, NSURL,
};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentRuleList, WKContentRuleListStore, WKDownload, WKFrameInfo,
    WKMediaCaptureType, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKNavigationType,
    WKOpenPanelParameters, WKPermissionDecision, WKPreferences, WKSecurityOrigin, WKUIDelegate,
    WKURLSchemeHandler, WKURLSchemeTask, WKUserContentController, WKWebView,
    WKWebViewConfiguration, WKWebpagePreferences, WKWebsiteDataStore, WKWindowFeatures,
};
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

/// The window's first size, and the narrowest it goes: the whole title fits in it.
const SIZE: NSSize = NSSize::new(1080.0, 760.0);
const NARROWEST: NSSize = NSSize::new(820.0, 320.0);

/// Whether this macOS has everything the window needs.
pub fn available() -> bool {
    let info = NSProcessInfo::processInfo();
    let oldest = NSOperatingSystemVersion {
        majorVersion: decide::OLDEST_MACOS,
        minorVersion: 0,
        patchVersion: 0,
    };
    decide::available(info.operatingSystemVersion().majorVersion)
        && info.isOperatingSystemAtLeastVersion(oldest)
}

/// Show `message` in a window until it ends. Never returns.
pub fn run(message: Message) -> ! {
    let Some(mtm) = MainThreadMarker::new() else {
        finish(End::Internal)
    };
    let app = NSApplication::sharedApplication(mtm);

    // A window, and no Dock icon or menu bar. Inside Kehikot.app this process takes the app's
    // bundle for its own, so a Dock icon would be Kehikot's icon with Kehikot's name under it,
    // on a window whose one claim is that it is not Kehikot.
    if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
        finish(End::Protection("the window without a Dock icon"));
    }
    // Never brought back by the system: the page is not kept anywhere to bring back.
    app.disableRelaunchOnLogin();
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    quiet_defaults();
    app.setMainMenu(Some(&menu(mtm)));

    let guard = Guard::new(message, mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*guard)));
    app.run();
    finish(End::Closed)
}

/// Process-wide defaults, for this run only (nothing is written): no state restoration, and no
/// items AppKit adds to a menu by itself.
fn quiet_defaults() {
    let yes = NSNumber::new_bool(true);
    let yes: &AnyObject = &yes;
    let defaults = NSDictionary::<NSString, AnyObject>::from_slices(
        &[
            ns_string!("ApplePersistenceIgnoreState"),
            ns_string!("NSDisabledDictationMenuItem"),
            ns_string!("NSDisabledCharacterPaletteMenuItem"),
        ],
        &[yes, yes, yes],
    );
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
}

/// The keys that work: close, quit, and cut, copy, paste, select all. No print, no services, no
/// find, no reload.
fn menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let item = |title: &NSString, action, key: &NSString| unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), title, Some(action), key)
    };
    let list = NSMenu::initWithTitle(mtm.alloc(), ns_string!("Page"));
    list.addItem(&item(
        ns_string!("Close"),
        sel!(performClose:),
        ns_string!("w"),
    ));
    list.addItem(&item(ns_string!("Quit"), sel!(terminate:), ns_string!("q")));
    list.addItem(&item(ns_string!("Cut"), sel!(cut:), ns_string!("x")));
    list.addItem(&item(ns_string!("Copy"), sel!(copy:), ns_string!("c")));
    list.addItem(&item(ns_string!("Paste"), sel!(paste:), ns_string!("v")));
    list.addItem(&item(
        ns_string!("Select All"),
        sel!(selectAll:),
        ns_string!("a"),
    ));
    let top = NSMenu::initWithTitle(mtm.alloc(), ns_string!(""));
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(&list));
    top.addItem(&holder);
    top
}

struct State {
    title: String,
    /// The page, until it is served. It is served once.
    html: RefCell<Option<Vec<u8>>>,
    /// Whether the first navigation, its answer and its commit have been let through.
    navigated: Cell<bool>,
    answered: Cell<bool>,
    committed: Cell<bool>,
    window: RefCell<Option<Retained<NSWindow>>>,
    view: RefCell<Option<Retained<PageView>>>,
}

define_class!(
    /// The delegate of everything: the app, the window, the page's navigations, what the page
    /// asks of a person, and the scheme the page is served from. Every answer to the page is no.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct Guard;

    unsafe impl NSObjectProtocol for Guard {}

    unsafe impl NSApplicationDelegate for Guard {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            self.compile_rules();
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _: &NSApplication) -> NSApplicationTerminateReply {
            finish(End::Closed)
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_restorable_state(&self, _: &NSApplication) -> bool {
            true
        }
    }

    unsafe impl NSWindowDelegate for Guard {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _: &NSWindow) -> bool {
            finish(End::Closed)
        }
    }

    unsafe impl WKURLSchemeHandler for Guard {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start_task(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            self.serve(task);
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop_task(&self, _: &WKWebView, _: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }

    unsafe impl WKNavigationDelegate for Guard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:preferences:decisionHandler:))]
        fn decide_navigation(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            preferences: &WKWebpagePreferences,
            answer: &DynBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>,
        ) {
            let allowed = self.may_navigate(action, preferences);
            let policy = if allowed {
                self.ivars().navigated.set(true);
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            };
            answer.call((policy, NonNull::from(preferences)));
            if !allowed && !self.ivars().navigated.get() {
                finish(End::Protection("the page's first load"));
            }
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_answer(
            &self,
            _: &WKWebView,
            response: &WKNavigationResponse,
            answer: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let allowed = self.may_show(response);
            let policy = if allowed {
                self.ivars().answered.set(true);
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Cancel
            };
            answer.call((policy,));
            if !allowed && !self.ivars().answered.get() {
                finish(End::Protection("the page's response headers"));
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, view: &WKWebView, _: Option<&WKNavigation>) {
            self.show(view);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_early(&self, _: &WKWebView, _: Option<&WKNavigation>, _: &NSError) {
            self.load_failed();
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(&self, _: &WKWebView, _: Option<&WKNavigation>, _: &NSError) {
            self.load_failed();
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_gone(&self, _: &WKWebView) {
            // Never loaded again: the next process would be a page nobody pressed for.
            finish(End::Page("the page's process stopped"))
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _: &WKWebView, _: &WKNavigationAction, download: &WKDownload) {
            unsafe { download.cancel(None) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn answer_download(&self, _: &WKWebView, _: &WKNavigationResponse, download: &WKDownload) {
            unsafe { download.cancel(None) };
        }
    }

    unsafe impl WKUIDelegate for Guard {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            _: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            None
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, _: &WKWebView, _: &NSString, _: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            done.call(());
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(
            &self,
            _: &WKWebView,
            _: &NSString,
            _: &WKFrameInfo,
            done: &DynBlock<dyn Fn(Bool)>,
        ) {
            done.call((Bool::NO,));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(
            &self,
            _: &WKWebView,
            _: &NSString,
            _: Option<&NSString>,
            _: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(
            &self,
            _: &WKWebView,
            _: &WKOpenPanelParameters,
            _: &WKFrameInfo,
            done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            done.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media_capture(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &WKFrameInfo,
            _: WKMediaCaptureType,
            answer: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            answer.call((WKPermissionDecision::Deny,));
        }

        #[unsafe(method(webView:requestDeviceOrientationAndMotionPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn motion(
            &self,
            _: &WKWebView,
            _: &WKSecurityOrigin,
            _: &WKFrameInfo,
            answer: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            answer.call((WKPermissionDecision::Deny,));
        }
    }
);

impl Guard {
    fn new(message: Message, mtm: MainThreadMarker) -> Retained<Self> {
        let guard = mtm.alloc::<Self>().set_ivars(State {
            title: title::window_title(&message.title),
            html: RefCell::new(Some(message.html)),
            navigated: Cell::new(false),
            answered: Cell::new(false),
            committed: Cell::new(false),
            window: RefCell::new(None),
            view: RefCell::new(None),
        });
        unsafe { msg_send![super(guard), init] }
    }

    /// Compile the rule list, in a folder only this run uses, and open when it is there.
    fn compile_rules(&self) {
        let Some(url) = scratch() else {
            finish(End::Protection("the rule list's folder"))
        };
        let mtm = self.mtm();
        let Some(store) = (unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) }) else {
            finish(End::Protection("the rule list's store"))
        };
        let guard = self.retained();
        // The store is held by the block until it has answered.
        let held = store.clone();
        let done = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            let _ = &held;
            let list = unsafe { Retained::retain(list) };
            match list {
                Some(list) if error.is_null() => guard.open(&list),
                _ => finish(End::Protection("the rule list")),
            }
        });
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str(policy::RULES_NAME)),
                Some(&NSString::from_str(policy::RULES)),
                Some(&done),
            );
        }
    }

    /// Make the window and the web view, with every protection on and read back, and ask for the
    /// page. The window is shown when the page is in it (`show`).
    fn open(&self, rules: &WKContentRuleList) {
        let mtm = self.mtm();
        let named = unsafe { rules.identifier() }.to_string() == policy::RULES_NAME;
        must(&[("the rule list", named)]);

        let config = self.configuration(rules);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), SIZE);
        let view = PageView::new(frame, &config, mtm);
        self.close_view(&view);

        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                frame,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let name = NSString::from_str(&self.ivars().title);
        window.setTitle(&name);
        window.setContentMinSize(NARROWEST);
        window.setRestorable(false);
        window.setTabbingMode(NSWindowTabbingMode::Disallowed);
        // Full screen would take the title bar, and what it says, off the screen.
        window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenNone);
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        window.setContentView(Some(&view));
        window.makeFirstResponder(Some(&view));
        window.center();
        must(&[
            ("the window's title", window.title() == name),
            (
                "the window without full screen",
                window.collectionBehavior() == NSWindowCollectionBehavior::FullScreenNone,
            ),
            ("the window's close button", window.delegate().is_some()),
        ]);

        let Some(url) = NSURL::URLWithString(&NSString::from_str(policy::PAGE)) else {
            finish(End::Internal)
        };
        self.ivars().window.replace(Some(window));
        self.ivars().view.replace(Some(view.clone()));
        let request = NSURLRequest::requestWithURL(&url);
        if unsafe { view.loadRequest(&request) }.is_none() {
            finish(End::Page("the page did not load"));
        }
    }

    /// A configuration with every protection that belongs on one, each read back.
    fn configuration(&self, rules: &WKContentRuleList) -> Retained<WKWebViewConfiguration> {
        let mtm = self.mtm();
        unsafe {
            let config = WKWebViewConfiguration::new(mtm);

            // Nothing is kept, and nothing anybody is signed in to is here.
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));

            // No scripts of ours, no message handlers: there is no way from the page to this
            // process but the delegate methods above.
            let controller = WKUserContentController::new(mtm);
            controller.addContentRuleList(rules);
            config.setUserContentController(&controller);

            let page = WKWebpagePreferences::new(mtm);
            must(&[(
                "Lockdown Mode",
                page.respondsToSelector(sel!(setLockdownModeEnabled:))
                    && page.respondsToSelector(sel!(isLockdownModeEnabled)),
            )]);
            page.setLockdownModeEnabled(true);
            config.setDefaultWebpagePreferences(Some(&page));

            let preferences = WKPreferences::new(mtm);
            must(&[(
                "element full screen off",
                preferences.respondsToSelector(sel!(setElementFullscreenEnabled:)),
            )]);
            preferences.setElementFullscreenEnabled(false);
            preferences.setJavaScriptCanOpenWindowsAutomatically(false);
            // Off: it is a lookup of addresses, and there are none.
            preferences.setFraudulentWebsiteWarningEnabled(false);
            config.setPreferences(&preferences);

            config.setAllowsAirPlayForMediaPlayback(false);
            config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
            if config.respondsToSelector(sel!(setWritingToolsBehavior:)) {
                // NSWritingToolsBehaviorNone (macOS 15).
                let _: () = msg_send![&*config, setWritingToolsBehavior: -1isize];
            }

            config.setURLSchemeHandler_forURLScheme(
                Some(ProtocolObject::from_ref(self)),
                &NSString::from_str(policy::SCHEME),
            );
            must(&protections(&config));
            config
        }
    }

    /// What is set on the web view itself, and everything the configuration has on it once more:
    /// a web view keeps a copy of the configuration it was given.
    fn close_view(&self, view: &PageView) {
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(self)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(self)));
            view.setAllowsBackForwardNavigationGestures(false);
            view.setAllowsLinkPreview(false);
            // Not inspectable, in a debug build either (the property is from macOS 13.3).
            let inspects = view.respondsToSelector(sel!(setInspectable:));
            if inspects {
                view.setInspectable(false);
            }
            must(&protections(&view.configuration()));
            must(&[
                (
                    "the page's navigations",
                    view.navigationDelegate().is_some(),
                ),
                ("what the page may ask", view.UIDelegate().is_some()),
                ("the web inspector off", !inspects || !view.isInspectable()),
                (
                    "back and forward off",
                    !view.allowsBackForwardNavigationGestures(),
                ),
                ("link previews off", !view.allowsLinkPreview()),
            ]);
        }
    }

    fn may_navigate(&self, action: &WKNavigationAction, on: &WKWebpagePreferences) -> bool {
        unsafe {
            on.setLockdownModeEnabled(true);
            decide::may_navigate(&Navigation {
                url: &address(&action.request()),
                main_frame: action.targetFrame().is_some_and(|f| f.isMainFrame()),
                already: self.ivars().navigated.get(),
                ours: action.navigationType() == WKNavigationType::Other,
                download: action.shouldPerformDownload(),
                lockdown: on.isLockdownModeEnabled(),
            })
        }
    }

    fn may_show(&self, response: &WKNavigationResponse) -> bool {
        let answer = unsafe { response.response() };
        let Some(http) = answer.downcast_ref::<NSHTTPURLResponse>() else {
            return false;
        };
        let url = http.URL().and_then(|u| u.absoluteString());
        let shown = Answer {
            url: &url.map(|u| u.to_string()).unwrap_or_default(),
            main_frame: unsafe { response.isForMainFrame() },
            status: http.statusCode(),
            can_show: unsafe { response.canShowMIMEType() },
            already: self.ivars().answered.get(),
        };
        decide::may_show(&shown, |name| {
            http.valueForHTTPHeaderField(&NSString::from_str(name))
                .map(|v| v.to_string())
        })
    }

    /// The page is in the web view: put the window on the screen and say so.
    fn show(&self, view: &WKWebView) {
        let state = self.ivars();
        let url = unsafe { view.URL() }.and_then(|u| u.absoluteString());
        let here = url.is_some_and(|u| u.to_string() == policy::PAGE);
        if state.committed.replace(true) || !here || !state.answered.get() {
            finish(End::Page("the page left its address"));
        }
        let window = state.window.borrow();
        let Some(window) = &*window else {
            finish(End::Internal)
        };
        window.makeKeyAndOrderFront(None);
        // The host that starts it is not the app in front, so being asked is not enough.
        window.orderFrontRegardless();
        #[allow(deprecated)]
        NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
        watch::opened();
        end::say_ready();
    }

    fn load_failed(&self) {
        // After the page is up this is a navigation that was denied.
        if !self.ivars().committed.get() {
            finish(End::Page("the page did not load"));
        }
    }

    /// Answer the scheme: the page, once, with its headers. Anything else is an error.
    fn serve(&self, task: &ProtocolObject<dyn WKURLSchemeTask>) {
        let request = unsafe { task.request() };
        let method = request.HTTPMethod().map(|m| m.to_string());
        let served = self.ivars().html.borrow().is_none();
        let page = if decide::may_serve(&address(&request), method.as_deref().unwrap_or(""), served)
        {
            self.ivars().html.borrow_mut().take()
        } else {
            None
        };
        let (Some(page), Some(url)) = (page, request.URL()) else {
            let error = NSError::new(404, ns_string!("kehikko-page"));
            unsafe { task.didFailWithError(&error) };
            return;
        };
        let Some(response) = response(&url, page.len()) else {
            finish(End::Protection("the page's response headers"))
        };
        unsafe {
            task.didReceiveResponse(&response);
            task.didReceiveData(&NSData::with_bytes(&page));
            task.didFinish();
        }
    }

    fn retained(&self) -> Retained<Self> {
        objc2::Message::retain(self)
    }
}

/// The one answer, with every header of `policy::headers`.
fn response(url: &NSURL, length: usize) -> Option<Retained<NSHTTPURLResponse>> {
    let headers = policy::headers(length);
    let names: Vec<_> = headers.iter().map(|(n, _)| NSString::from_str(n)).collect();
    let values: Vec<_> = headers.iter().map(|(_, v)| NSString::from_str(v)).collect();
    let fields = NSDictionary::from_retained_objects(
        &names.iter().map(|n| &**n).collect::<Vec<_>>(),
        &values,
    );
    NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
        NSHTTPURLResponse::alloc(),
        url,
        200,
        Some(ns_string!("HTTP/1.1")),
        Some(&fields),
    )
}

/// Every protection that reads back from a configuration.
fn protections(config: &WKWebViewConfiguration) -> Vec<Protection> {
    unsafe {
        let preferences = config.preferences();
        let controller = config.userContentController();
        let scheme = NSString::from_str(policy::SCHEME);
        vec![
            (
                "the store that keeps nothing",
                !config.websiteDataStore().isPersistent(),
            ),
            (
                "Lockdown Mode",
                config.defaultWebpagePreferences().isLockdownModeEnabled(),
            ),
            (
                "a page without our scripts",
                controller.userScripts().count() == 0,
            ),
            (
                "element full screen off",
                !preferences.isElementFullscreenEnabled(),
            ),
            (
                "new windows off",
                !preferences.javaScriptCanOpenWindowsAutomatically(),
            ),
            (
                "address lookups off",
                !preferences.isFraudulentWebsiteWarningEnabled(),
            ),
            ("AirPlay off", !config.allowsAirPlayForMediaPlayback()),
            (
                "media that waits for a press",
                config.mediaTypesRequiringUserActionForPlayback() == WKAudiovisualMediaTypes::All,
            ),
            (
                "the page's scheme",
                config.urlSchemeHandlerForURLScheme(&scheme).is_some(),
            ),
        ]
    }
}

/// End unless all of them are on.
fn must(protections: &[Protection]) {
    if let Err(what) = decide::all_on(protections) {
        finish(End::Protection(what));
    }
}

fn address(request: &NSURLRequest) -> String {
    request
        .URL()
        .and_then(|u| u.absoluteString())
        .map(|u| u.to_string())
        .unwrap_or_default()
}

/// A new folder, readable by this person only, for the compiled rule list. Never WebKit's
/// default place: that is shared with the app this binary is shipped in.
fn scratch() -> Option<Retained<NSURL>> {
    use std::os::unix::ffi::OsStrExt;
    let template = std::env::temp_dir().join("kehikko-page.XXXXXX");
    let mut path = std::ffi::CString::new(template.as_os_str().as_bytes())
        .ok()?
        .into_bytes_with_nul();
    // mkdtemp makes it 0700, under a name nothing else has.
    if unsafe { libc::mkdtemp(path.as_mut_ptr().cast()) }.is_null() {
        return None;
    }
    path.pop();
    let path = String::from_utf8(path).ok()?;
    SCRATCH.set(path.clone().into()).ok()?;
    Some(NSURL::fileURLWithPath_isDirectory(
        &NSString::from_str(&path),
        true,
    ))
}

define_class!(
    /// The web view, with what a person could do by accident taken away: nothing is dropped on
    /// it, no service is offered the text, and the context menu keeps copy and paste.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    struct PageView;

    unsafe impl NSObjectProtocol for PageView {}

    impl PageView {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, _event: &NSEvent) {
            menu.setAllowsContextMenuPlugIns(false);
            for item in menu.itemArray().iter() {
                let identifier = item.identifier().map(|i| i.to_string());
                if !decide::keeps_menu_item(identifier.as_deref()) {
                    menu.removeItem(&item);
                }
            }
        }

        #[unsafe(method_id(validRequestorForSendType:returnType:))]
        fn no_services(
            &self,
            _send: Option<&NSPasteboardType>,
            _answer: Option<&NSPasteboardType>,
        ) -> Option<Retained<AnyObject>> {
            None
        }

        /// The dictionary (⌃⌘D, a three-finger tap), which looks the word up beyond this machine.
        #[unsafe(method(quickLookWithEvent:))]
        fn no_look_up(&self, _event: &NSEvent) {}
    }

    // A file dropped on a page is a file the page can read.
    unsafe impl NSDraggingDestination for PageView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::None
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::None
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_for_drag(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            false
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            false
        }
    }
);

impl PageView {
    fn new(
        frame: NSRect,
        config: &WKWebViewConfiguration,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let view = mtm.alloc::<Self>().set_ivars(());
        unsafe { msg_send![super(view), initWithFrame: frame, configuration: config] }
    }
}

/// Foundation and the Objective-C runtime only: no application, no window, no web view.
#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;

    #[test]
    fn the_classes_register_with_the_signatures_the_system_expects() {
        // A debug build checks every method against its protocol or superclass here, and panics.
        assert!(Guard::class()
            .instance_method(sel!(webView:startURLSchemeTask:))
            .is_some());
        assert!(PageView::class()
            .instance_method(sel!(willOpenMenu:withEvent:))
            .is_some());
        for denied in [
            sel!(webView:decidePolicyForNavigationAction:preferences:decisionHandler:),
            sel!(webView:decidePolicyForNavigationResponse:decisionHandler:),
            sel!(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:),
            sel!(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:),
            sel!(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:),
            sel!(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:),
            sel!(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:),
            sel!(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:),
            sel!(webView:navigationAction:didBecomeDownload:),
            sel!(webView:navigationResponse:didBecomeDownload:),
            sel!(webViewWebContentProcessDidTerminate:),
            sel!(windowShouldClose:),
        ] {
            assert!(Guard::class().instance_method(denied).is_some(), "{denied}");
        }
    }

    /// The methods it overrides are there to be overridden: a name WebKit or AppKit does not
    /// have would be a protection nobody asks.
    #[test]
    fn what_is_overridden_exists_in_the_web_view() {
        for overridden in [
            sel!(willOpenMenu:withEvent:),
            sel!(validRequestorForSendType:returnType:),
            sel!(quickLookWithEvent:),
            sel!(draggingEntered:),
            sel!(draggingUpdated:),
            sel!(prepareForDragOperation:),
            sel!(performDragOperation:),
        ] {
            assert!(
                WKWebView::class().instance_method(overridden).is_some(),
                "{overridden}"
            );
        }
        for there in [sel!(setLockdownModeEnabled:), sel!(isLockdownModeEnabled)] {
            assert!(
                WKWebpagePreferences::class()
                    .instance_method(there)
                    .is_some(),
                "{there}"
            );
        }
    }

    #[test]
    fn the_answer_passes_its_own_check_as_foundation_keeps_it() {
        let url = NSURL::URLWithString(&NSString::from_str(policy::PAGE)).unwrap();
        let kept = response(&url, 12).unwrap();
        let address = kept.URL().unwrap().absoluteString().unwrap().to_string();
        let shown = Answer {
            url: &address,
            main_frame: true,
            status: kept.statusCode(),
            can_show: true,
            already: false,
        };
        assert!(decide::may_show(&shown, |name| {
            kept.valueForHTTPHeaderField(&NSString::from_str(name))
                .map(|v| v.to_string())
        }));
        assert_eq!(kept.MIMEType().unwrap().to_string(), "text/html");
        assert_eq!(kept.textEncodingName().unwrap().to_string(), "utf-8");
    }

    #[test]
    fn the_request_is_for_the_pages_address_as_it_is_compared() {
        let url = NSURL::URLWithString(&NSString::from_str(policy::PAGE)).unwrap();
        let request = NSURLRequest::requestWithURL(&url);
        assert_eq!(address(&request), policy::PAGE);
        assert_eq!(request.HTTPMethod().unwrap().to_string(), "GET");
    }
}
