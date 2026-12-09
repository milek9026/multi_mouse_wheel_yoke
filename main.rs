use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

static LANG_PL: AtomicBool = AtomicBool::new(false);

fn is_pl() -> bool {
    LANG_PL.load(Ordering::Relaxed)
}

fn set_language(code: &str) -> bool {
    match code {
        "en" => LANG_PL.store(false, Ordering::Relaxed),
        "pl" => LANG_PL.store(true, Ordering::Relaxed),
        _ => return false,
    }
    true
}

macro_rules! say {
    ($en:literal, $pl:literal $(, $a:expr)* $(,)?) => {
        if is_pl() { println!($pl $(, $a)*) } else { println!($en $(, $a)*) }
    };
}

macro_rules! esay {
    ($en:literal, $pl:literal $(, $a:expr)* $(,)?) => {
        if is_pl() { eprintln!($pl $(, $a)*) } else { eprintln!($en $(, $a)*) }
    };
}

macro_rules! tr {
    ($en:expr, $pl:expr) => {
        if is_pl() { $pl } else { $en }
    };
}

use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM},
        System::{Console::SetConsoleCtrlHandler, LibraryLoader::GetModuleHandleW},
        UI::{
            Input::{
                GetRawInputData, RegisterRawInputDevices, HRAWINPUT,
                RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
                RIDEV_INPUTSINK, RID_INPUT,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW,
                GetMessageW, RegisterClassW, SetTimer, TranslateMessage,
                MSG, WNDCLASSW, WM_INPUT, WM_TIMER,
                WINDOW_EX_STYLE, WINDOW_STYLE,
            },
        },
    },
};

#[derive(Clone, Serialize, Deserialize)]
struct MouseConfig {
    axis_x: String,
    axis_y: String,
    sens_x: f32,
    sens_y: f32,
    spring: f32,
    reset_btn: String,
    #[serde(default)]
    buttons: BTreeMap<String, String>,
}

impl Default for MouseConfig {
    fn default() -> Self {
        Self {
            axis_x: "NONE".into(),
            axis_y: "NONE".into(),
            sens_x: 1.0,
            sens_y: 1.0,
            spring: 0.0,
            reset_btn: "NONE".into(),
            buttons: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SavedData {
    language: String,
    active_mice: BTreeMap<usize, MouseConfig>,
    presets: BTreeMap<String, BTreeMap<usize, MouseConfig>>,
}

impl Default for SavedData {
    fn default() -> Self {
        let mut mice = BTreeMap::new();

        let mut a = MouseConfig::default();
        a.axis_x = "LX".into();
        a.axis_y = "LY".into();
        mice.insert(1, a);

        let mut b = MouseConfig::default();
        b.axis_x = "RX".into();
        b.axis_y = "RY".into();
        mice.insert(2, b);

        Self {
            language: "en".into(),
            active_mice: mice,
            presets: BTreeMap::new(),
        }
    }
}

struct Runtime {
    data: SavedData,
    device_ids: BTreeMap<isize, usize>,
    next_id: usize,
    axes: BTreeMap<usize, [f32; 6]>,
    bridge: Box<dyn Write + Send>,
    child: Option<Child>,
    config_path: PathBuf,
    last_sent: Option<String>,
    held: BTreeMap<usize, u32>,
    identify: Option<usize>,
    monitor: bool,
}

struct DryRun;

impl Write for DryRun {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for l in String::from_utf8_lossy(buf).lines() {
            println!("[dry-run] {l}");
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const MOUSE_COUNT_SCALE: f32 = 40.0;
const SPRING_TIMER_ID: usize = 1;
const SPRING_TICK_MS: u32 = 16;

const MOUSE_MOVE_ABSOLUTE: u16 = 0x0001;

static GLOBAL: OnceLock<Arc<Mutex<Runtime>>> = OnceLock::new();

fn axis_index(name: &str) -> Option<usize> {
    match name {
        "LX" => Some(0),
        "LY" => Some(1),
        "RX" => Some(2),
        "RY" => Some(3),
        "LT" => Some(4),
        "RT" => Some(5),
        _ => None,
    }
}

const MOUSE_BUTTONS: [&str; 5] = ["LEFT", "RIGHT", "MIDDLE", "X1", "X2"];
const RI_ANY_DOWN: u16 = 0x0001 | 0x0004 | 0x0010 | 0x0040 | 0x0100;

fn button_flags(name: &str) -> Option<(u16, u16)> {
    match name {
        "LEFT" => Some((0x0001, 0x0002)),
        "RIGHT" => Some((0x0004, 0x0008)),
        "MIDDLE" => Some((0x0010, 0x0020)),
        "X1" => Some((0x0040, 0x0080)),
        "X2" => Some((0x0100, 0x0200)),
        _ => None,
    }
}

fn pad_bit(name: &str) -> Option<u32> {
    match name {
        "A" => Some(1 << 0),
        "B" => Some(1 << 1),
        "X" => Some(1 << 2),
        "Y" => Some(1 << 3),
        "LB" => Some(1 << 4),
        "RB" => Some(1 << 5),
        "BACK" => Some(1 << 6),
        "START" => Some(1 << 7),
        "LS" => Some(1 << 8),
        "RS" => Some(1 << 9),
        "GUIDE" => Some(1 << 10),
        "UP" => Some(1 << 16),
        "DOWN" => Some(1 << 17),
        "LEFT" => Some(1 << 18),
        "RIGHT" => Some(1 << 19),
        _ => None,
    }
}

fn save(data: &SavedData, config_path: &std::path::Path) {
    match serde_json::to_string_pretty(data) {
        Ok(json) => {
            if let Err(e) = fs::write(config_path, json) {
                esay!("Failed to save configuration: {e}", "Nie udało się zapisać konfiguracji: {e}");
            }
        }
        Err(e) => esay!("Failed to serialize configuration: {e}", "Nie udało się przygotować konfiguracji: {e}"),
    }
}

fn send_pad(runtime: &mut Runtime) {
    let mut total = [0.0f32; 6];

    for values in runtime.axes.values() {
        for i in 0..6 {
            total[i] += values[i];
        }
    }

    for value in total.iter_mut().take(4) {
        *value = value.clamp(-32768.0, 32767.0);
    }

    for value in total.iter_mut().skip(4) {
        *value = value.clamp(0.0, 255.0);
    }

    let lx = (total[0] + 32768.0) / 65535.0;
    let ly = (total[1] + 32768.0) / 65535.0;
    let rx = (total[2] + 32768.0) / 65535.0;
    let ry = (total[3] + 32768.0) / 65535.0;
    let lt = total[4] / 255.0;
    let rt = total[5] / 255.0;

    let mask: u32 = runtime.held.values().fold(0, |acc, v| acc | v);
    let line = format!("{lx},{ly},{rx},{ry},{lt},{rt},{mask}\n");

    if runtime.last_sent.as_deref() == Some(line.as_str()) {
        return;
    }

    if let Err(e) = runtime.bridge.write_all(line.as_bytes()) {
        esay!("Failed to send controller state: {e}", "Błąd wysyłania stanu kontrolera: {e}");
        return;
    }

    if let Err(e) = runtime.bridge.flush() {
        esay!("Failed to flush controller state: {e}", "Błąd opróżniania bufora kontrolera: {e}");
        return;
    }

    runtime.last_sent = Some(line);
}

fn shutdown(runtime: &mut Runtime) {
    save(&runtime.data, &runtime.config_path);
    let _ = runtime.bridge.write_all(b"quit\n");
    let _ = runtime.bridge.flush();

    let child = match runtime.child.as_mut() {
        Some(c) => c,
        None => return,
    };

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            _ => break,
        }
    }

    let _ = child.kill();
    let _ = child.wait();
}

fn write_raw(shared: &Arc<Mutex<Runtime>>, line: &str) {
    if let Ok(mut runtime) = shared.lock() {
        let _ = runtime.bridge.write_all(line.as_bytes());
        let _ = runtime.bridge.flush();
        runtime.last_sent = None;
    }
}

fn run_test(shared: &Arc<Mutex<Runtime>>) {
    say!(
        "Test: pressing A and sweeping the left stick for ~3 s. Keep the gamepad tester page focused.",
        "Test: naciskam A i ruszam lewym drążkiem przez ~3 s. Miej otwartą stronę testera pada."
    );
    let step = Duration::from_millis(20);

    for _ in 0..3 {
        for i in 0..50 {
            let t = i as f32 / 50.0 * std::f32::consts::TAU;
            let x = 0.5 + 0.5 * t.sin();
            let y = 0.5 + 0.5 * t.cos();
            let a = if i < 25 { 1 } else { 0 };
            write_raw(shared, &format!("{x},{y},0.5,0.5,0,0,{a}\n"));
            thread::sleep(step);
        }
    }

    write_raw(shared, "0.5,0.5,0.5,0.5,0,0,0\n");
    if let Ok(mut runtime) = shared.lock() {
        send_pad(&mut runtime);
    }
    say!("Test finished.", "Test zakończony.");
}

fn apply_spring(runtime: &mut Runtime) {
    let mut changed = false;
    let springs: Vec<(usize, f32)> = runtime
        .data
        .active_mice
        .iter()
        .filter(|(_, c)| c.spring > 0.0)
        .map(|(id, c)| (*id, c.spring))
        .collect();

    for (id, spring) in springs {
        if let Some(values) = runtime.axes.get_mut(&id) {
            for v in values.iter_mut() {
                if *v != 0.0 {
                    *v *= 1.0 - spring;
                    if v.abs() < 0.5 {
                        *v = 0.0;
                    }
                    changed = true;
                }
            }
        }
    }

    if changed {
        send_pad(runtime);
    }
}

unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> BOOL {
    if let Some(shared) = GLOBAL.get() {
        if let Ok(mut runtime) = shared.lock() {
            shutdown(&mut runtime);
        }
    }
    std::process::exit(0);
}

fn handle_mouse(runtime: &mut Runtime, device: isize, dx: i32, dy: i32, buttons: u16) {
    let activity = dx != 0 || dy != 0 || buttons & RI_ANY_DOWN != 0;

    if let Some(target) = runtime.identify {
        if activity {
            runtime.identify = None;
            runtime.device_ids.retain(|_, v| *v != target);
            runtime.device_ids.insert(device, target);
            runtime.data.active_mice.entry(target).or_default();
            runtime.axes.entry(target).or_insert([0.0; 6]);
            say!("This mouse is now mouse {target}.", "Ta mysz to teraz mysz {target}.");
            return;
        }
    }

    let id = match runtime.device_ids.get(&device) {
        Some(id) => *id,
        None => {
            let id = runtime.next_id;
            runtime.next_id += 1;
            runtime.device_ids.insert(device, id);
            runtime.data.active_mice.entry(id).or_default();
            runtime.axes.entry(id).or_insert([0.0; 6]);
            say!("Detected mouse {id}", "Wykryto mysz {id}");
            id
        }
    };

    if runtime.monitor && (activity || buttons != 0) {
        println!("[monitor] mouse {id} (device {device:#x}): dx={dx} dy={dy} buttons={buttons:#06x}");
    }

    let config = match runtime.data.active_mice.get(&id).cloned() {
        Some(c) => c,
        None => return,
    };

    let mut reset = false;

    for &name in MOUSE_BUTTONS.iter() {
        let (down, up) = match button_flags(name) {
            Some(f) => f,
            None => continue,
        };
        let pad = config.buttons.get(name).and_then(|p| pad_bit(p));

        if buttons & down != 0 {
            if config.reset_btn == name {
                reset = true;
            } else if let Some(bit) = pad {
                *runtime.held.entry(id).or_insert(0) |= bit;
            }
        }

        if buttons & up != 0 {
            if let Some(bit) = pad {
                *runtime.held.entry(id).or_insert(0) &= !bit;
            }
        }
    }

    if reset {
        runtime.axes.insert(id, [0.0; 6]);
        send_pad(runtime);
        return;
    }

    let values = runtime.axes.entry(id).or_insert([0.0; 6]);

    if let Some(index) = axis_index(&config.axis_x) {
        let delta = dx as f32 * config.sens_x * MOUSE_COUNT_SCALE;
        values[index] += if index == 1 || index == 3 {
            -delta
        } else {
            delta
        };
    }

    if let Some(index) = axis_index(&config.axis_y) {
        let delta = dy as f32 * config.sens_y * MOUSE_COUNT_SCALE;
        values[index] += if index == 1 || index == 3 {
            -delta
        } else {
            delta
        };
    }

    for value in values.iter_mut().take(4) {
        *value = value.clamp(-32768.0, 32767.0);
    }

    for value in values.iter_mut().skip(4) {
        *value = value.clamp(0.0, 255.0);
    }

    send_pad(runtime);
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TIMER && wparam.0 == SPRING_TIMER_ID {
        if let Some(shared) = GLOBAL.get() {
            if let Ok(mut runtime) = shared.lock() {
                apply_spring(&mut runtime);
            }
        }
        return LRESULT(0);
    }

    if msg == WM_INPUT {
        let mut size = 0u32;
        let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;

        let result = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut std::ffi::c_void),
            RID_INPUT,
            None,
            &mut size,
            header_size,
        );

        if result == u32::MAX || size == 0 {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        let mut buffer = vec![0u8; size as usize];

        let result = GetRawInputData(
            HRAWINPUT(lparam.0 as *mut std::ffi::c_void),
            RID_INPUT,
            Some(buffer.as_mut_ptr() as *mut _),
            &mut size,
            header_size,
        );

        if result != u32::MAX {
            let raw: RAWINPUT = std::ptr::read_unaligned(buffer.as_ptr() as *const RAWINPUT);

            if raw.header.dwType == 0 {
                let mouse = raw.data.mouse;
                let absolute = mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE != 0;
                let (dx, dy) = if absolute { (0, 0) } else { (mouse.lLastX, mouse.lLastY) };
                let buttons = mouse.Anonymous.Anonymous.usButtonFlags;
                let device = raw.header.hDevice.0 as isize;

                if let Some(shared) = GLOBAL.get() {
                    if let Ok(mut runtime) = shared.lock() {
                        handle_mouse(&mut runtime, device, dx, dy, buttons);
                    }
                }
            }
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

const BRIDGE_REL: [&str; 4] = ["HidBridge", "bin", "Release", "net10.0"];

fn find_bridge(exe_dir: &Path) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(custom) = std::env::var("MMC_BRIDGE_PATH") {
        candidates.push(PathBuf::from(custom));
    }

    let mut roots: Vec<PathBuf> = exe_dir.ancestors().take(5).map(Path::to_path_buf).collect();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }

    for root in roots {
        let mut dir = root.clone();
        for part in BRIDGE_REL {
            dir.push(part);
        }
        candidates.push(dir.join("HidBridge.exe"));
    }

    candidates.push(exe_dir.join("HidBridge.exe"));

    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| {
            let tried: Vec<String> = candidates.iter().map(|p| p.display().to_string()).collect();
            format!(
                "{}\n  {}",
                tr!(
                    "HidBridge.exe not found. Build the bridge (dotnet build -c Release in the HidBridge folder) or set MMC_BRIDGE_PATH. Paths checked:",
                    "Nie znaleziono HidBridge.exe. Zbuduj mostek (dotnet build -c Release w folderze HidBridge) lub ustaw MMC_BRIDGE_PATH. Sprawdzone ścieżki:"
                ),
                tried.join("\n  ")
            )
        })
}

fn start_bridge(exe_dir: &Path) -> Result<(Child, ChildStdin, BufReader<std::process::ChildStdout>), String> {
    let bridge_exe = find_bridge(exe_dir)?;
    let bridge_dir = bridge_exe
        .parent()
        .ok_or(tr!("Cannot determine bridge folder", "Nie można ustalić folderu mostka"))?
        .to_path_buf();

    say!("Starting bridge: {}", "Uruchamiam mostek: {}", bridge_exe.display());

    let mut child = Command::new(&bridge_exe)
        .current_dir(&bridge_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("{} {e}", tr!("Failed to start HidBridge.exe:", "Nie udało się uruchomić HidBridge.exe:")))?;

    let bridge_stdin = child.stdin.take()
        .ok_or(tr!("Cannot open bridge stdin", "Nie można otworzyć wejścia mostka"))?;

    let stdout = child.stdout.take()
        .ok_or(tr!("Cannot read bridge stdout", "Nie można odczytać wyjścia mostka"))?;

    Ok((child, bridge_stdin, BufReader::new(stdout)))
}

fn print_help() {
    say!("Commands:", "Komendy:");
    say!("  list                              show configured mice", "  list                              pokaż skonfigurowane myszy");
    say!("  add <id>                          add a mouse configuration", "  add <id>                          dodaj konfigurację myszy");
    say!("  remove <id>                       remove a mouse configuration", "  remove <id>                       usuń konfigurację myszy");
    say!("  bind <id> <axisX> <axisY>         axes: LX LY RX RY LT RT NONE", "  bind <id> <ośX> <ośY>             osie: LX LY RX RY LT RT NONE");
    say!("  sens <id> <X> <Y>                 sensitivity (0-20)", "  sens <id> <X> <Y>                 czułość (0-20)");
    say!("  spring <id> <0.0-0.95>            return-to-center strength (0 = off)", "  spring <id> <0.0-0.95>            siła powrotu do środka (0 = wyłączony)");
    say!("  btn <id> <LEFT|RIGHT|MIDDLE|X1|X2|NONE>   reset button", "  btn <id> <LEFT|RIGHT|MIDDLE|X1|X2|NONE>   przycisk resetu");
    say!("  bindbtn <id> <mouseBtn> <padBtn>  map a mouse button to a pad button (LEFT RIGHT MIDDLE X1 X2 -> A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT NONE)", "  bindbtn <id> <przyciskMyszy> <przyciskPada>  przypisz przycisk myszy do przycisku pada (LEFT RIGHT MIDDLE X1 X2 -> A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT NONE)");
    say!("  identify <id>                     then move/click the mouse that should become <id>", "  identify <id>                     potem ruszyj/kliknij mysz, która ma być <id>");
    say!("  devices                           show detected mouse devices and their IDs", "  devices                           pokaż wykryte urządzenia myszy i ich ID");
    say!("  monitor                           toggle live mouse event log (debug)", "  monitor                           włącz/wyłącz podgląd zdarzeń myszy (debug)");
    say!("  test                              press A + move left stick (wakes the pad in browsers)", "  test                              naciśnij A i ruszaj drążkiem (budzi pada w przeglądarce)");
    say!("  reset                             zero all axes", "  reset                             wyzeruj wszystkie osie");
    say!("  preset save <name>                save current mice as a preset", "  preset save <nazwa>               zapisz preset");
    say!("  preset load <name>                load a preset", "  preset load <nazwa>               wczytaj preset");
    say!("  lang <en|pl>                      change language", "  lang <en|pl>                      zmień język");
    say!("  save                              write config.json", "  save                              zapisz config.json");
    say!("  quit                              save and exit", "  quit                              zapisz i wyjdź");
}

fn fail_shutdown(shared: &Arc<Mutex<Runtime>>) {
    if let Ok(mut runtime) = shared.lock() {
        shutdown(&mut runtime);
    }
}

fn main() {
    let exe_dir = std::env::current_exe()
        .expect("cannot determine program path")
        .parent()
        .expect("program has no parent folder")
        .to_path_buf();

    let config_path = exe_dir.join("config.json");

    let data = match fs::read_to_string(&config_path) {
        Ok(text) => match serde_json::from_str::<SavedData>(&text) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("Invalid config.json / Nieprawidłowy config.json ({e}). Using defaults / Używam ustawień domyślnych.");
                SavedData::default()
            }
        },
        Err(_) => SavedData::default(),
    };

    if !set_language(&data.language) {
        set_language("en");
    }

    let dry_run = std::env::args().any(|a| a == "--dry-run");

    let (child, bridge): (Option<Child>, Box<dyn Write + Send>) = if dry_run {
        say!(
            "Dry-run mode: no HIDMaestro bridge is started; controller states are printed instead.",
            "Tryb dry-run: mostek HIDMaestro nie jest uruchamiany; stany kontrolera są wypisywane."
        );
        (None, Box::new(DryRun))
    } else {
        say!("Starting HIDMaestro...", "Uruchamianie HIDMaestro...");

        let (mut child, bridge_stdin, mut reader) = match start_bridge(&exe_dir) {
            Ok(result) => result,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };

        let mut ready = String::new();

        match reader.read_line(&mut ready) {
            Ok(0) => {
                esay!("HidBridge exited before READY. HIDMaestro requires administrator rights (see the message above).", "HidBridge zakończył działanie przed READY. HIDMaestro wymaga uruchomienia z uprawnieniami administratora (sprawdź komunikat powyżej).");
                let _ = child.kill();
                std::process::exit(1);
            }
            Ok(_) if ready.trim() == "READY" => {}
            Ok(_) => {
                esay!("HIDMaestro did not report READY. Response: {}", "HIDMaestro nie zgłosił READY. Odpowiedź: {}", ready.trim());
                let _ = child.kill();
                std::process::exit(1);
            }
            Err(e) => {
                esay!("Failed to read READY: {e}", "Błąd odczytu READY: {e}");
                let _ = child.kill();
                std::process::exit(1);
            }
        }

        say!("HIDMaestro connected.", "HIDMaestro połączony.");
        (Some(child), Box::new(bridge_stdin))
    };

    let mut axes = BTreeMap::new();
    for id in data.active_mice.keys() {
        axes.insert(*id, [0.0; 6]);
    }

    let runtime = Runtime {
        data,
        device_ids: BTreeMap::new(),
        next_id: 1,
        axes,
        bridge,
        child,
        config_path: config_path.clone(),
        last_sent: None,
        held: BTreeMap::new(),
        identify: None,
        monitor: false,
    };

    let shared = Arc::new(Mutex::new(runtime));
    let _ = GLOBAL.set(shared.clone());

    print_help();

    let command_state = shared.clone();

    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }

    thread::spawn(move || {
        loop {
            print!("multi-mouse> ");
            let _ = io::stdout().flush();

            let mut line = String::new();

            match io::stdin().read_line(&mut line) {
                Ok(0) | Err(_) => {
                    if let Ok(mut state) = command_state.lock() {
                        shutdown(&mut state);
                    }
                    std::process::exit(0);
                }
                Ok(_) => {}
            }

            let args: Vec<&str> = line.split_whitespace().collect();

            if args.is_empty() {
                continue;
            }

            let mut state = match command_state.lock() {
                Ok(s) => s,
                Err(_) => continue,
            };

            match args[0] {
                "list" => {
                    for (id, config) in &state.data.active_mice {
                        say!(
                            "Mouse {id}: X={} Y={} sensX={} sensY={} spring={} reset-btn={} buttons=[{}]",
                            "Mysz {id}: X={} Y={} sensX={} sensY={} spring={} reset-btn={} przyciski=[{}]",
                            config.axis_x,
                            config.axis_y,
                            config.sens_x,
                            config.sens_y,
                            config.spring,
                            config.reset_btn,
                            config.buttons.iter().map(|(m, p)| format!("{m}={p}")).collect::<Vec<_>>().join(",")
                        );
                    }
                }

                "add" if args.len() == 2 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        state.data.active_mice.entry(id).or_default();
                        state.axes.entry(id).or_insert([0.0; 6]);
                        say!("Added mouse {id}.", "Dodano mysz {id}.");
                    } else {
                        say!("Invalid mouse ID.", "Nieprawidłowe ID myszy.");
                    }
                }

                "remove" if args.len() == 2 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        state.data.active_mice.remove(&id);
                        state.axes.remove(&id);
                        state.held.remove(&id);
                        say!("Removed mouse {id} configuration.", "Usunięto konfigurację myszy {id}.");
                    }
                }

                "bind" if args.len() == 4 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        let x = args[2].to_uppercase();
                        let y = args[3].to_uppercase();

                        if (x == "NONE" || axis_index(&x).is_some())
                            && (y == "NONE" || axis_index(&y).is_some())
                        {
                            if let Some(config) = state.data.active_mice.get_mut(&id) {
                                config.axis_x = x;
                                config.axis_y = y;
                                state.axes.insert(id, [0.0; 6]);
                                send_pad(&mut state);
                                say!("Changed mapping of mouse {id}.", "Zmieniono mapowanie myszy {id}.");
                            } else {
                                say!("Mouse {id} not found.", "Nie znaleziono myszy {id}.");
                            }
                        } else {
                            say!("Invalid axis. Use LX, LY, RX, RY, LT, RT or NONE.", "Nieprawidłowa oś. Użyj LX, LY, RX, RY, LT, RT lub NONE.");
                        }
                    }
                }

                "bindbtn" if args.len() == 4 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        let mouse_btn = args[2].to_uppercase();
                        let pad_btn = args[3].to_uppercase();

                        if button_flags(&mouse_btn).is_none() {
                            say!("Invalid mouse button. Use LEFT, RIGHT, MIDDLE, X1 or X2.", "Nieprawidłowy przycisk myszy. Użyj LEFT, RIGHT, MIDDLE, X1 lub X2.");
                        } else if pad_btn != "NONE" && pad_bit(&pad_btn).is_none() {
                            say!("Invalid pad button. Use A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT or NONE.", "Nieprawidłowy przycisk pada. Użyj A B X Y LB RB BACK START LS RS GUIDE UP DOWN LEFT RIGHT lub NONE.");
                        } else if let Some(config) = state.data.active_mice.get_mut(&id) {
                            if pad_btn == "NONE" {
                                config.buttons.remove(&mouse_btn);
                            } else {
                                config.buttons.insert(mouse_btn.clone(), pad_btn.clone());
                            }
                            state.held.insert(id, 0);
                            send_pad(&mut state);
                            say!("Mouse {id}: {} -> {}.", "Mysz {id}: {} -> {}.", mouse_btn, pad_btn);
                        } else {
                            say!("Mouse {id} not found.", "Nie znaleziono myszy {id}.");
                        }
                    } else {
                        say!("Invalid mouse ID.", "Nieprawidłowe ID myszy.");
                    }
                }

                "identify" if args.len() == 2 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        state.identify = Some(id);
                        say!("Move or click the mouse that should become mouse {id}...", "Ruszyj lub kliknij mysz, która ma być myszą {id}...");
                    } else {
                        say!("Invalid mouse ID.", "Nieprawidłowe ID myszy.");
                    }
                }

                "devices" => {
                    if state.device_ids.is_empty() {
                        say!("No mouse input seen yet. Move a mouse.", "Brak wykrytych myszy. Ruszyj myszą.");
                    }
                    for (dev, id) in &state.device_ids {
                        say!("  device {:#x} -> mouse {}", "  urządzenie {:#x} -> mysz {}", dev, id);
                    }
                }

                "monitor" => {
                    state.monitor = !state.monitor;
                    if state.monitor {
                        say!("Monitor ON.", "Podgląd WŁĄCZONY.");
                    } else {
                        say!("Monitor OFF.", "Podgląd WYŁĄCZONY.");
                    }
                }

                "sens" if args.len() == 4 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        if let (Ok(x), Ok(y)) =
                            (args[2].parse::<f32>(), args[3].parse::<f32>())
                        {
                            if x.is_finite() && y.is_finite() {
                                if let Some(config) = state.data.active_mice.get_mut(&id) {
                                    config.sens_x = x.clamp(0.0, 20.0);
                                    config.sens_y = y.clamp(0.0, 20.0);
                                    say!("Changed sensitivity of mouse {id}.", "Zmieniono czułość myszy {id}.");
                                }
                            }
                        }
                    }
                }

                "spring" if args.len() == 3 => {
                    if let (Ok(id), Ok(v)) =
                        (args[1].parse::<usize>(), args[2].parse::<f32>())
                    {
                        if v.is_finite() {
                            if let Some(config) = state.data.active_mice.get_mut(&id) {
                                config.spring = v.clamp(0.0, 0.95);
                                say!("Set spring {:.2} for mouse {id} (0 = disabled).", "Ustawiono spring {:.2} dla myszy {id} (0 = wyłączony).", config.spring);
                            }
                        }
                    }
                }

                "btn" if args.len() == 3 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        if let Some(config) = state.data.active_mice.get_mut(&id) {
                            let name = args[2].to_uppercase();
                            if name == "NONE" || button_flags(&name).is_some() {
                                config.reset_btn = name;
                                say!("Set reset button of mouse {id}.", "Ustawiono przycisk resetu myszy {id}.");
                            } else {
                                say!("Invalid button. Use LEFT, RIGHT, MIDDLE, X1, X2 or NONE.", "Nieprawidłowy przycisk. Użyj LEFT, RIGHT, MIDDLE, X1, X2 lub NONE.");
                            }
                        }
                    }
                }

                "reset" | "0" => {
                    for axes in state.axes.values_mut() {
                        *axes = [0.0; 6];
                    }
                    state.held.clear();
                    send_pad(&mut state);
                    say!("Axes reset.", "Wyzerowano osie.");
                }

                "save" => {
                    save(&state.data, &state.config_path);
                    say!("Configuration saved.", "Konfiguracja zapisana.");
                }

                "preset" if args.len() == 3 => {
                    match args[1] {
                        "save" => {
                            let current_mice = state.data.active_mice.clone();
                            state.data.presets.insert(args[2].to_string(), current_mice);
                            say!("Preset saved.", "Preset zapisany.");
                        }
                        "load" => {
                            if let Some(preset) = state.data.presets.get(args[2]).cloned() {
                                state.data.active_mice = preset;
                                state.axes.clear();
                                state.held.clear();

                                let ids: Vec<_> =
                                    state.data.active_mice.keys().copied().collect();

                                for id in ids {
                                    state.axes.insert(id, [0.0; 6]);
                                }

                                send_pad(&mut state);
                                say!("Preset loaded.", "Preset wczytany.");
                            } else {
                                say!("Preset not found.", "Nie znaleziono presetu.");
                            }
                        }
                        _ => say!("Usage: preset save/load <name>", "Użycie: preset save/load <nazwa>"),
                    }
                }

                "help" => print_help(),

                "test" => {
                    drop(state);
                    run_test(&command_state);
                }

                "lang" if args.len() == 2 => {
                    let code = args[1].to_lowercase();
                    if set_language(&code) {
                        state.data.language = code;
                        say!("Language set to English.", "Ustawiono język polski.");
                    } else {
                        say!("Unknown language. Use: lang en | lang pl", "Nieznany język. Użyj: lang en | lang pl");
                    }
                }

                "quit" | "exit" => {
                    say!("Shutting down...", "Zamykanie programu...");
                    shutdown(&mut state);
                    std::process::exit(0);
                }

                _ => say!("Unknown command. Type help.", "Nieznana komenda. Wpisz help."),
            }
        }
    });

    unsafe {
        let instance = match GetModuleHandleW(None) {
            Ok(module) => module,
            Err(e) => {
                esay!("Cannot get module handle: {e}", "Nie można pobrać uchwytu modułu: {e}");
                fail_shutdown(&shared);
                return;
            }
        };

        let class_name: Vec<u16> =
            "MultiMouseRawInput\0".encode_utf16().collect();

        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };

        if RegisterClassW(&wc) == 0 {
            esay!("Failed to register window class.", "Nie udało się zarejestrować klasy okna.");
            fail_shutdown(&shared);
            return;
        }

        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WINDOW_STYLE(0),
            0, 0, 0, 0,
            HWND(std::ptr::null_mut()),
            None,
            instance,
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                esay!("Failed to create Raw Input window: {e}", "Nie udało się utworzyć okna Raw Input: {e}");
                fail_shutdown(&shared);
                return;
            }
        };

        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];

        if let Err(e) = RegisterRawInputDevices(
            &devices,
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        ) {
            esay!("Failed to register mice for Raw Input: {e}", "Nie udało się zarejestrować myszy: {e}");
            fail_shutdown(&shared);
            return;
        }

        SetTimer(hwnd, SPRING_TIMER_ID, SPRING_TICK_MS, None);

        say!("Raw Input active. Type help.", "Raw Input aktywny. Wpisz help.");

        let mut msg = MSG::default();

        while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    fail_shutdown(&shared);
    say!("Program finished.", "Program zakończony.");
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_DOWN: u16 = 0x0001;
    const LEFT_UP: u16 = 0x0002;
    const MIDDLE_DOWN: u16 = 0x0010;

    fn runtime() -> Runtime {
        let data = SavedData::default();
        let mut axes = BTreeMap::new();
        for id in data.active_mice.keys() {
            axes.insert(*id, [0.0; 6]);
        }
        Runtime {
            data,
            device_ids: BTreeMap::new(),
            next_id: 1,
            axes,
            bridge: Box::new(io::sink()),
            child: None,
            config_path: PathBuf::new(),
            last_sent: None,
            held: BTreeMap::new(),
            identify: None,
            monitor: false,
        }
    }

    fn mask_of(rt: &Runtime) -> u32 {
        rt.last_sent
            .as_ref()
            .unwrap()
            .trim()
            .rsplit(',')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    #[test]
    fn movement_changes_axis_and_first_device_is_mouse_1() {
        let mut rt = runtime();
        handle_mouse(&mut rt, 100, 50, 0, 0);
        assert_eq!(rt.device_ids.get(&100), Some(&1));
        assert!(rt.axes[&1][0] > 0.0);
    }

    #[test]
    fn reset_button_zeroes_only_that_mouse() {
        let mut rt = runtime();
        rt.data.active_mice.get_mut(&1).unwrap().reset_btn = "MIDDLE".into();
        handle_mouse(&mut rt, 100, 50, 30, 0);
        handle_mouse(&mut rt, 200, 20, 20, 0);
        assert!(rt.axes[&1][0] != 0.0 && rt.axes[&2][2] != 0.0);

        handle_mouse(&mut rt, 100, 0, 0, MIDDLE_DOWN);
        assert_eq!(rt.axes[&1], [0.0; 6]);
        assert!(rt.axes[&2][2] != 0.0);
    }

    #[test]
    fn mouse_button_maps_to_pad_button_press_and_release() {
        let mut rt = runtime();
        rt.data.active_mice.get_mut(&1).unwrap().buttons.insert("LEFT".into(), "A".into());
        handle_mouse(&mut rt, 100, 0, 0, LEFT_DOWN);
        assert_eq!(mask_of(&rt), 1);
        handle_mouse(&mut rt, 100, 0, 0, LEFT_UP);
        assert_eq!(mask_of(&rt), 0);
    }

    #[test]
    fn dpad_and_multiple_mice_buttons_combine() {
        let mut rt = runtime();
        rt.data.active_mice.get_mut(&1).unwrap().buttons.insert("LEFT".into(), "UP".into());
        rt.data.active_mice.get_mut(&2).unwrap().buttons.insert("LEFT".into(), "B".into());
        handle_mouse(&mut rt, 100, 0, 0, 0);
        handle_mouse(&mut rt, 200, 0, 0, 0);
        handle_mouse(&mut rt, 100, 0, 0, LEFT_DOWN);
        handle_mouse(&mut rt, 200, 0, 0, LEFT_DOWN);
        assert_eq!(mask_of(&rt), (1 << 16) | 2);
        handle_mouse(&mut rt, 100, 0, 0, LEFT_UP);
        assert_eq!(mask_of(&rt), 2);
    }

    #[test]
    fn reset_button_takes_precedence_over_pad_mapping() {
        let mut rt = runtime();
        {
            let cfg = rt.data.active_mice.get_mut(&1).unwrap();
            cfg.reset_btn = "LEFT".into();
            cfg.buttons.insert("LEFT".into(), "A".into());
        }
        handle_mouse(&mut rt, 100, 10, 0, 0);
        handle_mouse(&mut rt, 100, 0, 0, LEFT_DOWN);
        assert_eq!(rt.axes[&1], [0.0; 6]);
        assert_eq!(mask_of(&rt), 0);
    }

    #[test]
    fn identify_assigns_next_active_device_to_requested_id() {
        let mut rt = runtime();
        handle_mouse(&mut rt, 100, 1, 0, 0);
        rt.identify = Some(2);
        handle_mouse(&mut rt, 100, 1, 0, 0);
        assert_eq!(rt.device_ids.get(&100), Some(&2));
        assert!(rt.identify.is_none());
        handle_mouse(&mut rt, 100, 10, 0, 0);
        assert!(rt.axes[&2][2] != 0.0);
    }

    #[test]
    fn identify_creates_config_for_new_id() {
        let mut rt = runtime();
        rt.identify = Some(7);
        handle_mouse(&mut rt, 555, 0, 0, LEFT_DOWN);
        assert_eq!(rt.device_ids.get(&555), Some(&7));
        assert!(rt.data.active_mice.contains_key(&7));
    }

    #[test]
    fn old_config_without_buttons_field_still_loads() {
        let json = r#"{"language":"en","active_mice":{"1":{"axis_x":"LX","axis_y":"LY","sens_x":1.0,"sens_y":1.0,"spring":0.0,"reset_btn":"NONE"}},"presets":{}}"#;
        let data: SavedData = serde_json::from_str(json).unwrap();
        assert!(data.active_mice[&1].buttons.is_empty());
    }

    #[test]
    fn button_and_pad_names_are_recognised() {
        for b in MOUSE_BUTTONS {
            assert!(button_flags(b).is_some());
        }
        for p in ["A", "B", "X", "Y", "LB", "RB", "BACK", "START", "LS", "RS", "GUIDE", "UP", "DOWN", "LEFT", "RIGHT"] {
            assert!(pad_bit(p).is_some());
        }
        assert!(pad_bit("Z").is_none());
    }
}
