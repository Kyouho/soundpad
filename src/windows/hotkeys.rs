//! Atajos globales con RegisterHotKey. El hilo duerme hasta que se pulsa uno,
//! así que no consume CPU.

use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use soundpad_core::hotkey::Hotkey;
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
            RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU,
            VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE,
            PeekMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN,
        },
    },
};

pub enum KeyEvent {
    /// Posición del atajo en la última lista registrada.
    Pressed(usize),
    /// Combinación leída al grabar; `None` si se pulsó Escape.
    Captured(Option<Hotkey>),
}

enum Request {
    /// Registra la lista y responde con las posiciones que Windows no aceptó.
    Set(Vec<Hotkey>, Sender<Vec<usize>>),
    /// Quita los atajos y lee la próxima combinación, hasta el siguiente `Set`.
    Capture,
}

pub struct Hotkeys {
    thread_id: u32,
    requests: Sender<Request>,
}

type Listener = Box<dyn Fn(KeyEvent)>;

thread_local! {
    /// Windows llama al gancho en el mismo hilo que lo instaló.
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

impl Hotkeys {
    pub fn new(listener: impl Fn(KeyEvent) + Send + 'static) -> Self {
        let (requests, incoming) = channel();
        let (ready, started) = channel();
        thread::spawn(move || {
            LISTENER.set(Some(Box::new(listener)));
            run(ready, incoming);
        });
        Self {
            thread_id: started.recv().unwrap_or(0),
            requests,
        }
    }

    /// Reemplaza todos los atajos. Devuelve las posiciones que ya usa otro programa.
    pub fn set(&self, hotkeys: Vec<Hotkey>) -> Vec<usize> {
        let all = (0..hotkeys.len()).collect();
        let (reply, answer) = channel();
        self.send(Request::Set(hotkeys, reply));
        answer.recv().unwrap_or(all)
    }

    /// Mientras dura, ninguna tecla llega a otros programas: hay que llamar a
    /// `set` en cuanto se reciba la combinación o se cancele.
    pub fn capture(&self) {
        self.send(Request::Capture);
    }

    fn send(&self, request: Request) {
        if self.requests.send(request).is_ok() {
            // SAFETY: solo envía un aviso sin punteros a la cola del hilo.
            unsafe { PostThreadMessageW(self.thread_id, WM_APP, 0, 0) };
        }
    }
}

fn notify(event: KeyEvent) {
    LISTENER.with_borrow(|listener| {
        if let Some(listener) = listener {
            listener(event);
        }
    });
}

fn run(ready: Sender<u32>, requests: Receiver<Request>) {
    let mut message = MSG::default();
    let mut hook: HHOOK = null_mut();
    let mut registered = 0;
    // SAFETY: `message` es válido durante cada llamada. Los atajos y el gancho se
    // ponen y se quitan siempre desde este mismo hilo, como exige Windows.
    unsafe {
        // Crea la cola del hilo antes de que nadie le envíe mensajes.
        PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());

        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            match message.message {
                WM_HOTKEY => notify(KeyEvent::Pressed(message.wParam)),
                WM_APP => {
                    while let Ok(request) = requests.try_recv() {
                        for id in 0..registered {
                            UnregisterHotKey(null_mut(), id);
                        }
                        registered = 0;
                        if !hook.is_null() {
                            UnhookWindowsHookEx(hook);
                            hook = null_mut();
                        }
                        match request {
                            Request::Capture => {
                                hook =
                                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), null_mut(), 0);
                            }
                            Request::Set(hotkeys, reply) => {
                                registered = hotkeys.len() as i32;
                                let rejected = (0..registered)
                                    .zip(&hotkeys)
                                    .filter(|(id, h)| {
                                        let modifiers = h.modifiers | MOD_NOREPEAT;
                                        RegisterHotKey(null_mut(), *id, modifiers, h.key) == 0
                                    })
                                    .map(|(id, _)| id as usize)
                                    .collect();
                                let _ = reply.send(rejected);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Lee una combinación. Deja pasar las teclas Ctrl, Alt, Shift y Win, y los
/// eventos de soltar, para que ninguna quede "pegada".
unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pressed = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    if code != HC_ACTION as i32 || !pressed {
        // SAFETY: se reenvían los mismos argumentos recibidos.
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }
    // SAFETY: con HC_ACTION, `lparam` apunta a un KBDLLHOOKSTRUCT válido.
    let key = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode };
    let is_modifier = [
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
        VK_SHIFT,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LWIN,
        VK_RWIN,
    ]
    .contains(&(key as u16));
    if is_modifier {
        // SAFETY: se reenvían los mismos argumentos recibidos.
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }
    // SAFETY: GetAsyncKeyState acepta cualquier código de tecla.
    let down = |key: u16| unsafe { GetAsyncKeyState(key.into()) } < 0;
    let mut modifiers = 0;
    for (bit, held) in [
        (MOD_CONTROL, down(VK_CONTROL)),
        (MOD_ALT, down(VK_MENU)),
        (MOD_SHIFT, down(VK_SHIFT)),
        (MOD_WIN, down(VK_LWIN) || down(VK_RWIN)),
    ] {
        if held {
            modifiers |= bit;
        }
    }
    let cancelled = key == VK_ESCAPE as u32 && modifiers == 0;
    notify(KeyEvent::Captured(
        (!cancelled).then_some(Hotkey { modifiers, key }),
    ));
    1
}
