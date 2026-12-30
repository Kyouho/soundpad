//! Atajos globales con RegisterHotKey. El hilo duerme hasta que se pulsa uno,
//! así que no consume CPU.

use std::{
    ptr::null_mut,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use soundpad_core::hotkey::Hotkey;
use windows_sys::Win32::{
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
        WindowsAndMessaging::{
            GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
        },
    },
};

struct Request {
    hotkeys: Vec<Hotkey>,
    /// Recibe las posiciones que Windows no aceptó.
    reply: Sender<Vec<usize>>,
}

pub struct Hotkeys {
    thread_id: u32,
    requests: Sender<Request>,
}

impl Hotkeys {
    /// `pressed` recibe la posición del atajo en la última lista registrada.
    pub fn new(pressed: impl Fn(usize) + Send + 'static) -> Self {
        let (requests, incoming) = channel();
        let (ready, started) = channel();
        thread::spawn(move || run(ready, incoming, pressed));
        Self {
            thread_id: started.recv().unwrap_or(0),
            requests,
        }
    }

    /// Reemplaza todos los atajos. Devuelve las posiciones que ya usa otro programa.
    pub fn set(&self, hotkeys: Vec<Hotkey>) -> Vec<usize> {
        let all = (0..hotkeys.len()).collect();
        let (reply, answer) = channel();
        if self.requests.send(Request { hotkeys, reply }).is_err() {
            return all;
        }
        // SAFETY: solo envía un aviso sin punteros a la cola del hilo.
        unsafe { PostThreadMessageW(self.thread_id, WM_APP, 0, 0) };
        answer.recv().unwrap_or(all)
    }
}

fn run(ready: Sender<u32>, requests: Receiver<Request>, pressed: impl Fn(usize)) {
    let mut message = MSG::default();
    // SAFETY: `message` es válido durante cada llamada, y los atajos se registran
    // y se quitan siempre desde este mismo hilo, como exige Windows.
    unsafe {
        // Crea la cola del hilo antes de que nadie le envíe mensajes.
        PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());

        let mut registered = 0;
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            match message.message {
                WM_HOTKEY => pressed(message.wParam),
                WM_APP => {
                    while let Ok(request) = requests.try_recv() {
                        for id in 0..registered {
                            UnregisterHotKey(null_mut(), id);
                        }
                        registered = request.hotkeys.len() as i32;
                        let rejected = (0..registered)
                            .zip(&request.hotkeys)
                            .filter(|(id, h)| {
                                let modifiers = h.modifiers | MOD_NOREPEAT;
                                RegisterHotKey(null_mut(), *id, modifiers, h.key) == 0
                            })
                            .map(|(id, _)| id as usize)
                            .collect();
                        let _ = request.reply.send(rejected);
                    }
                }
                _ => {}
            }
        }
    }
}
