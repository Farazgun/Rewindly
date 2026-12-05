use crate::{Error, Event};
use std::{sync::mpsc::Sender, time::Duration};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::pump_events::{EventLoopExtPumpEvents, PumpStatus},
    window::WindowId,
};

struct Handler;
impl ApplicationHandler for Handler {
    fn resumed(&mut self, _: &ActiveEventLoop) {}
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
pub struct Tray {
    events: EventLoop<()>,
    _icon: TrayIcon,
    open: MenuItem,
    record: MenuItem,
    exit: MenuItem,
}
impl Tray {
    pub fn new() -> Result<Self, Error> {
        let events = EventLoop::new()?;
        tray_icon::TrayIconEvent::set_event_handler(None::<fn(tray_icon::TrayIconEvent)>);
        let menu = Menu::new();
        let open = MenuItem::new("Открыть Rewindly", true, None);
        let record = MenuItem::new("Начать/Остановить запись", true, None);
        let exit = MenuItem::new("Выход", true, None);
        menu.append_items(&[&open, &record, &exit])?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Rewindly")
            .with_icon(Icon::from_resource(1, None)?)
            .with_menu(Box::new(menu))
            .build()?;
        Ok(Self {
            events,
            _icon: icon,
            open,
            record,
            exit,
        })
    }
    pub fn poll(&mut self, tx: &Sender<Event>) {
        if matches!(
            self.events
                .pump_app_events(Some(Duration::ZERO), &mut Handler),
            PumpStatus::Exit(_)
        ) {
            let _ = tx.send(Event::Eof);
        }
        for event in tray_icon::TrayIconEvent::receiver().try_iter() {
            if matches!(
                event,
                tray_icon::TrayIconEvent::DoubleClick {
                    button: tray_icon::MouseButton::Left,
                    ..
                }
            ) {
                let _ = tx.send(Event::Open);
            }
        }
        for item in MenuEvent::receiver().try_iter() {
            let action = if item.id == self.open.id() {
                Event::Open
            } else if item.id == self.record.id() {
                Event::TrayRecord
            } else if item.id == self.exit.id() {
                Event::Eof
            } else {
                continue;
            };
            let _ = tx.send(action);
        }
    }
}
