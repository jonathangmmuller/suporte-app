//! Suporte: terminal remoto sem janela, para ser usado por script.
//!
//! `<app> --terminal-cli <ID>`
//!   - lê comandos da entrada padrão, uma linha por comando;
//!   - escreve a saída do terminal remoto na saída padrão;
//!   - ao fim da entrada manda `exit` e sai com o código do shell remoto.
//!
//! Senha: a lembrada para o ID neste computador ou a variável `SUPORTE_SENHA`.
//! Tempo máximo: `SUPORTE_TEMPO` em segundos (padrão 600).

use crate::client::{Data, Interface, QualityStatus, VideoHandler};
use crate::ui_session_interface::{io_loop, InvokeUiSession, Session};
use hbb_common::{
    config::LocalConfig,
    log,
    message_proto::*,
    rendezvous_proto::ConnType,
};
use std::{
    io::{BufRead, Write},
    sync::{
        atomic::AtomicUsize,
        mpsc::{channel, Sender},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};

const TERMINAL_ID: i32 = 0;

enum Evento {
    Conectado,
    Saida(Vec<u8>),
    Aberto(bool, String),
    Fechado(i32),
    Erro(String),
}

#[derive(Clone, Default)]
pub struct CliHandler {
    tx: Arc<Mutex<Option<Sender<Evento>>>>,
    conectado: Arc<Mutex<bool>>,
}

impl CliHandler {
    fn enviar(&self, e: Evento) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            tx.send(e).ok();
        }
    }
    fn conectou(&self) {
        let mut c = self.conectado.lock().unwrap();
        if !*c {
            *c = true;
            self.enviar(Evento::Conectado);
        }
    }
}

impl InvokeUiSession for CliHandler {
    fn set_cursor_data(&self, _cd: CursorData) {}
    fn set_cursor_id(&self, _id: String) {}
    fn set_cursor_position(&self, _cp: CursorPosition) {}
    fn set_display(&self, _x: i32, _y: i32, _w: i32, _h: i32, _c: bool, _s: f64) {}
    fn switch_display(&self, _display: &SwitchDisplay) {}
    fn set_peer_info(&self, _peer_info: &PeerInfo) {
        self.conectou();
    }
    fn set_displays(&self, _displays: &Vec<DisplayInfo>) {}
    fn set_platform_additions(&self, _data: &str) {}
    fn on_connected(&self, _conn_type: ConnType) {
        self.conectou();
    }
    fn update_privacy_mode(&self) {}
    fn set_permission(&self, _name: &str, _value: bool) {}
    fn close_success(&self) {}
    fn update_quality_status(&self, _qs: QualityStatus) {}
    fn set_connection_type(&self, _is_secured: bool, _direct: bool, _stream_type: &str) {}
    fn set_fingerprint(&self, _fingerprint: String) {}
    fn job_error(&self, _id: i32, _err: String, _file_num: i32) {}
    fn job_done(&self, _id: i32, _file_num: i32) {}
    fn clear_all_jobs(&self) {}
    fn new_message(&self, _msg: String) {}
    fn update_transfer_list(&self) {}
    fn load_last_job(&self, _cnt: i32, _job_json: &str, _auto_start: bool) {}
    fn update_folder_files(
        &self,
        _id: i32,
        _entries: &Vec<FileEntry>,
        _path: String,
        _is_local: bool,
        _only_count: bool,
    ) {
    }
    fn confirm_delete_files(&self, _id: i32, _i: i32, _name: String) {}
    fn override_file_confirm(
        &self,
        _id: i32,
        _file_num: i32,
        _to: String,
        _is_upload: bool,
        _is_identical: bool,
    ) {
    }
    fn update_block_input_state(&self, _on: bool) {}
    fn job_progress(&self, _id: i32, _file_num: i32, _speed: f64, _finished_size: f64) {}
    fn adapt_size(&self) {}
    fn on_rgba(&self, _display: usize, _rgba: &mut scrap::ImageRgb) {}
    fn msgbox(&self, msgtype: &str, title: &str, text: &str, _link: &str, _retry: bool) {
        let t = msgtype.to_lowercase();
        if t.contains("error") || t.contains("password") || (t.contains("wait") && t.contains("accept")) {
            self.enviar(Evento::Erro(format!("{msgtype}: {title} {text}")));
        } else if !t.is_empty() && t != "connecting" && t != "success" {
            eprintln!("[suporte] {msgtype}: {title} {text}");
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn clipboard(&self, _content: String) {}
    fn cancel_msgbox(&self, _tag: &str) {}
    fn switch_back(&self, _id: &str) {}
    fn portable_service_running(&self, _running: bool) {}
    fn on_voice_call_started(&self) {}
    fn on_voice_call_closed(&self, _reason: &str) {}
    fn on_voice_call_waiting(&self) {}
    fn on_voice_call_incoming(&self) {}
    fn get_rgba(&self, _display: usize) -> *const u8 {
        std::ptr::null()
    }
    fn next_rgba(&self, _display: usize) {}
    #[cfg(all(feature = "vram", feature = "flutter"))]
    fn on_texture(&self, _display: usize, _texture: *mut std::ffi::c_void) {}
    fn set_multiple_windows_session(&self, _sessions: Vec<WindowsSession>) {}
    fn set_current_display(&self, _disp_idx: i32) {}
    #[cfg(feature = "flutter")]
    fn is_multi_ui_session(&self) -> bool {
        false
    }
    fn update_record_status(&self, _start: bool) {}
    fn printer_request(&self, _id: i32, _path: String) {}
    fn handle_screenshot_resp(&self, _sid: String, _msg: String) {}
    fn handle_terminal_response(&self, response: TerminalResponse) {
        use terminal_response::Union;
        match response.union {
            Some(Union::Opened(o)) => self.enviar(Evento::Aberto(o.success, o.message)),
            Some(Union::Data(d)) => {
                let bytes = if d.compressed {
                    hbb_common::compress::decompress(&d.data)
                } else {
                    d.data.to_vec()
                };
                self.enviar(Evento::Saida(bytes));
            }
            Some(Union::Closed(c)) => self.enviar(Evento::Fechado(c.exit_code)),
            Some(Union::Error(e)) => self.enviar(Evento::Erro(e.message)),
            _ => {}
        }
    }
}

/// Retorna o código de saída do processo.
pub fn run(args: &[String]) -> i32 {
    let Some(id) = args.first().cloned().filter(|s| !s.is_empty()) else {
        eprintln!("uso: --terminal-cli <ID>  (comandos pela entrada padrão)");
        return 64;
    };
    let tempo = std::env::var("SUPORTE_TEMPO")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(600);
    let senha = std::env::var("SUPORTE_SENHA").unwrap_or_default();

    let (tx, rx) = channel::<Evento>();
    let handler = CliHandler::default();
    *handler.tx.lock().unwrap() = Some(tx.clone());

    let session: Session<CliHandler> = Session {
        password: senha,
        ui_handler: handler,
        server_keyboard_enabled: Arc::new(RwLock::new(true)),
        server_file_transfer_enabled: Arc::new(RwLock::new(true)),
        server_clipboard_enabled: Arc::new(RwLock::new(true)),
        reconnect_count: Arc::new(AtomicUsize::new(0)),
        ..Default::default()
    };
    LocalConfig::set_remote_id(&id);
    session.lc.write().unwrap().initialize(
        id.clone(),
        ConnType::TERMINAL,
        None,
        false,
        VideoHandler::get_adapter_luid(),
        None,
        None,
        "",
    );
    {
        let s = session.clone();
        std::thread::spawn(move || {
            let round = s.connection_round_state.lock().unwrap().new_round();
            io_loop(s, round);
        });
    }

    let limite = Instant::now() + Duration::from_secs(tempo);
    let mut out = std::io::stdout();
    let mut codigo = 1;
    let mut aberto = false;
    loop {
        let falta = limite.saturating_duration_since(Instant::now());
        if falta.is_zero() {
            eprintln!("[suporte] tempo esgotado ({tempo} s)");
            codigo = 124;
            break;
        }
        match rx.recv_timeout(falta) {
            Ok(Evento::Conectado) if !aberto => {
                session.open_terminal(TERMINAL_ID, 50, 200);
            }
            Ok(Evento::Conectado) => {}
            Ok(Evento::Aberto(true, _)) => {
                aberto = true;
                let s = session.clone();
                std::thread::spawn(move || {
                    let stdin = std::io::stdin();
                    for linha in stdin.lock().lines() {
                        let Ok(linha) = linha else { break };
                        s.send_terminal_input(TERMINAL_ID, format!("{linha}\r"));
                    }
                    s.send_terminal_input(TERMINAL_ID, "exit\r".to_owned());
                });
            }
            Ok(Evento::Aberto(false, msg)) => {
                eprintln!("[suporte] terminal recusado: {msg}");
                codigo = 3;
                break;
            }
            Ok(Evento::Saida(b)) => {
                out.write_all(&b).ok();
                out.flush().ok();
            }
            Ok(Evento::Fechado(c)) => {
                codigo = c;
                break;
            }
            Ok(Evento::Erro(msg)) => {
                eprintln!("[suporte] {msg}");
                codigo = 2;
                break;
            }
            Err(_) => {
                eprintln!("[suporte] tempo esgotado ({tempo} s)");
                codigo = 124;
                break;
            }
        }
    }
    if aberto {
        session.close_terminal(TERMINAL_ID);
    }
    session.send(Data::Close);
    std::thread::sleep(Duration::from_millis(300));
    log::info!("terminal-cli {id} saiu com {codigo}");
    codigo
}
