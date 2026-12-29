//! Messages of the Mac with buttons.

use std::{collections::HashMap, process::Command, sync::Arc};

use anyhow::Result;
use block2::{DynBlock, RcBlock};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::{Bool, ProtocolObject}};
use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSSet, NSString};
use objc2_user_notifications::*;
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;

use crate::{app::Input, popup::Popup};

/// The button that is a click on the message itself.
const ITSELF: &str = "default";

pub struct Notifier {
    /// The Mac only takes them from a program that is in a bundle.
    by: Option<Arc<Mutex<Kinds>>>,
}

/// Which buttons there are has to be said before, once for each kind of message.
#[derive(Default)]
struct Kinds(HashMap<String, Vec<(String, String)>>);

struct Own(Mutex<UnboundedSender<Input>>);

define_class!(
    // SAFETY: nothing of the class above it is changed.
    #[unsafe(super(NSObject))]
    #[ivars = Own]
    struct Hears;

    unsafe impl NSObjectProtocol for Hears {}

    unsafe impl UNUserNotificationCenterDelegate for Hears {
        /// Also while the window of Wunoo is in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(&self, _: &UNUserNotificationCenter, _: &UNNotification, how: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            how.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn answered(&self, _: &UNUserNotificationCenter, said: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            let (tag, action) = (said.notification().request().identifier().to_string(), said.actionIdentifier());
            // SAFETY: names of the Mac.
            let input = unsafe {
                if *action == *UNNotificationDismissActionIdentifier {
                    Input::PopupDismissed { tag }
                } else if *action == *UNNotificationDefaultActionIdentifier {
                    Input::PopupAction { tag, action: ITSELF.into() }
                } else {
                    Input::PopupAction { tag, action: action.to_string() }
                }
            };
            let _ = self.ivars().0.lock().send(input);
            done.call(());
        }
    }
);

/// Buttons that are the same have the same name, whoever they are for.
fn kind(actions: &[(String, String)]) -> String {
    let mut h = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(actions, &mut h);
    format!("{:016x}", std::hash::Hasher::finish(&h))
}

impl Notifier {
    pub async fn start(tx: UnboundedSender<Input>) -> Result<Arc<Self>> {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            tracing::info!("messages have no buttons: Wunoo does not run as an app");
            return Ok(Arc::new(Self { by: None }));
        }
        let all = UNUserNotificationCenter::currentNotificationCenter();
        let hears = Hears::alloc().set_ivars(Own(Mutex::new(tx)));
        // SAFETY: as every object begins.
        let hears: Retained<Hears> = unsafe { msg_send![super(hears), init] };
        all.setDelegate(Some(ProtocolObject::from_ref(&*hears)));
        // It is there for as long as Wunoo runs, and nobody else holds it.
        std::mem::forget(hears);
        let said = RcBlock::new(|yes: Bool, _: *mut NSError| {
            if !yes.as_bool() {
                tracing::info!("the user wants no messages from Wunoo");
            }
        });
        all.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound, &said);
        Ok(Arc::new(Self { by: Some(Arc::default()) }))
    }

    pub async fn show(&self, p: Popup) -> Result<()> {
        let Some(kinds) = &self.by else { return plain(&p) };
        let actions: Vec<(String, String)> = p.actions.iter().filter(|a| a.0 != ITSELF).cloned().collect();
        let name = kind(&actions);
        let all = UNUserNotificationCenter::currentNotificationCenter();
        {
            let mut k = kinds.lock();
            if k.0.insert(name.clone(), actions).is_none() {
                all.setNotificationCategories(&k.made());
            }
        }
        let what = UNMutableNotificationContent::new();
        what.setTitle(&NSString::from_str(&p.title));
        what.setBody(&NSString::from_str(&p.body));
        what.setCategoryIdentifier(&NSString::from_str(&name));
        if p.urgent {
            what.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        // The same tag takes the place of what was there.
        let ask = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&p.tag), &what, None);
        let said = RcBlock::new(|e: *mut NSError| {
            // SAFETY: there is one, or nothing.
            if let Some(e) = unsafe { e.as_ref() } {
                tracing::debug!("a message is not shown: {}", e.localizedDescription());
            }
        });
        all.addNotificationRequest_withCompletionHandler(&ask, Some(&said));
        Ok(())
    }

    pub async fn close(&self, tag: &str) {
        if self.by.is_some() {
            let all = UNUserNotificationCenter::currentNotificationCenter();
            let this = NSArray::from_retained_slice(&[NSString::from_str(tag)]);
            all.removePendingNotificationRequestsWithIdentifiers(&this);
            all.removeDeliveredNotificationsWithIdentifiers(&this);
        }
    }
}

impl Kinds {
    fn made(&self) -> Retained<NSSet<UNNotificationCategory>> {
        let one = |(name, actions): (&String, &Vec<(String, String)>)| {
            let buttons: Vec<_> = actions
                .iter()
                .map(|(id, label)| UNNotificationAction::actionWithIdentifier_title_options(&NSString::from_str(id), &NSString::from_str(label), UNNotificationActionOptions::empty()))
                .collect();
            UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(name),
                &NSArray::from_retained_slice(&buttons),
                &NSArray::new(),
                UNNotificationCategoryOptions::CustomDismissAction,
            )
        };
        NSSet::from_retained_slice(&self.0.iter().map(one).collect::<Vec<_>>())
    }
}

/// Without buttons. What is in it is given beside the script, so that nothing of it is ever run.
fn plain(p: &Popup) -> Result<()> {
    let script = ["on run said", "display notification (item 2 of said) with title (item 1 of said)", "end run"];
    let mut c = Command::new("/usr/bin/osascript");
    for l in script {
        c.args(["-e", l]);
    }
    let mut child = c.arg("--").arg(&p.title).arg(&p.body).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
