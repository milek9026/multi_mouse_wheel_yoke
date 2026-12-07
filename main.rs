use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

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
            language: "pl".into(),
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
    bridge: ChildStdin,
    child: Child,
    config_path: PathBuf,
    last_sent: Option<String>,
}

const SPRING_TIMER_ID: usize = 1;
const SPRING_TICK_MS: u32 = 16;

const RI_MOUSE_LEFT_BUTTON_DOWN: u16 = 0x0001;
const RI_MOUSE_RIGHT_BUTTON_DOWN: u16 = 0x0004;
const RI_MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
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

fn button_mask(name: &str) -> Option<u16> {
    match name {
        "LEFT" => Some(RI_MOUSE_LEFT_BUTTON_DOWN),
        "RIGHT" => Some(RI_MOUSE_RIGHT_BUTTON_DOWN),
        "MIDDLE" => Some(RI_MOUSE_MIDDLE_BUTTON_DOWN),
        "X1" => Some(RI_MOUSE_BUTTON_4_DOWN),
        "X2" => Some(RI_MOUSE_BUTTON_5_DOWN),
        _ => None,
    }
}

fn save(data: &SavedData, config_path: &std::path::Path) {
    match serde_json::to_string_pretty(data) {
        Ok(json) => {
            if let Err(e) = fs::write(config_path, json) {
                eprintln!("Nie udało się zapisać konfiguracji: {e}");
            }
        }
        Err(e) => eprintln!("Nie udało się przygotować konfiguracji: {e}"),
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

    let line = format!("{lx},{ly},{rx},{ry},{lt},{rt}\n");

    if runtime.last_sent.as_deref() == Some(line.as_str()) {
        return;
    }

    if let Err(e) = runtime.bridge.write_all(line.as_bytes()) {
        eprintln!("Błąd wysyłania stanu kontrolera: {e}");
        return;
    }

    if let Err(e) = runtime.bridge.flush() {
        eprintln!("Błąd opróżniania bufora kontrolera: {e}");
        return;
    }

    runtime.last_sent = Some(line);
}

fn shutdown(runtime: &mut Runtime) {
    save(&runtime.data, &runtime.config_path);
    let _ = runtime.bridge.write_all(b"quit\n");
    let _ = runtime.bridge.flush();

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match runtime.child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            _ => break,
        }
    }

    let _ = runtime.child.kill();
    let _ = runtime.child.wait();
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
    let id = match runtime.device_ids.get(&device) {
        Some(id) => *id,
        None => {
            let id = runtime.next_id;
            runtime.next_id += 1;
            runtime.device_ids.insert(device, id);
            runtime.data.active_mice.entry(id).or_default();
            runtime.axes.entry(id).or_insert([0.0; 6]);
            println!("Wykryto mysz {id}");
            id
        }
    };

    let config = match runtime.data.active_mice.get(&id).cloned() {
        Some(c) => c,
        None => return,
    };

    let values = runtime.axes.entry(id).or_insert([0.0; 6]);

    if let Some(mask) = button_mask(&config.reset_btn) {
        if buttons & mask != 0 {
            *values = [0.0; 6];
            send_pad(runtime);
            return;
        }
    }

    if let Some(index) = axis_index(&config.axis_x) {
        let delta = dx as f32 * config.sens_x;
        values[index] += if index == 1 || index == 3 {
            -delta
        } else {
            delta
        };
    }

    if let Some(index) = axis_index(&config.axis_y) {
        let delta = dy as f32 * config.sens_y;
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
                "Nie znaleziono HidBridge.exe. Zbuduj mostek (dotnet build -c Release w folderze HidBridge) lub ustaw MMC_BRIDGE_PATH. Sprawdzone ścieżki:\n  {}",
                tried.join("\n  ")
            )
        })
}

fn start_bridge(exe_dir: &Path) -> Result<(Child, ChildStdin, BufReader<std::process::ChildStdout>), String> {
    let bridge_exe = find_bridge(exe_dir)?;
    let bridge_dir = bridge_exe
        .parent()
        .ok_or("Nie można ustalić folderu mostka")?
        .to_path_buf();

    println!("Uruchamiam mostek: {}", bridge_exe.display());

    let mut child = Command::new(&bridge_exe)
        .current_dir(&bridge_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("Nie udało się uruchomić HidBridge.exe: {e}"))?;

    let bridge_stdin = child.stdin.take()
        .ok_or("Nie można otworzyć wejścia mostka")?;

    let stdout = child.stdout.take()
        .ok_or("Nie można odczytać wyjścia mostka")?;

    Ok((child, bridge_stdin, BufReader::new(stdout)))
}

fn fail_shutdown(shared: &Arc<Mutex<Runtime>>) {
    if let Ok(mut runtime) = shared.lock() {
        shutdown(&mut runtime);
    }
}

fn main() {
    println!("Uruchamianie HIDMaestro...");

    let exe_dir = std::env::current_exe()
        .expect("Nie można ustalić folderu programu")
        .parent()
        .expect("Brak folderu programu")
        .to_path_buf();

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
            eprintln!("HidBridge zakończył działanie przed READY. HIDMaestro wymaga uruchomienia z uprawnieniami administratora (sprawdź komunikat powyżej).");
            let _ = child.kill();
            std::process::exit(1);
        }
        Ok(_) if ready.trim() == "READY" => {}
        Ok(_) => {
            eprintln!("HIDMaestro nie zgłosił READY. Odpowiedź: {}", ready.trim());
            let _ = child.kill();
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("Błąd odczytu READY: {e}");
            let _ = child.kill();
            std::process::exit(1);
        }
    }

    println!("HIDMaestro połączony.");

    let config_path = exe_dir.join("config.json");

    let data = match fs::read_to_string(&config_path) {
        Ok(text) => match serde_json::from_str::<SavedData>(&text) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("Nieprawidłowy config.json ({e}). Używam ustawień domyślnych.");
                SavedData::default()
            }
        },
        Err(_) => SavedData::default(),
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
        bridge: bridge_stdin,
        child,
        config_path: config_path.clone(),
        last_sent: None,
    };

    let shared = Arc::new(Mutex::new(runtime));
    let _ = GLOBAL.set(shared.clone());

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
                        println!(
                            "Mysz {id}: X={} Y={} sensX={} sensY={} spring={} btn={}",
                            config.axis_x,
                            config.axis_y,
                            config.sens_x,
                            config.sens_y,
                            config.spring,
                            config.reset_btn
                        );
                    }
                }

                "add" if args.len() == 2 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        state.data.active_mice.entry(id).or_default();
                        state.axes.entry(id).or_insert([0.0; 6]);
                        println!("Dodano mysz {id}.");
                    } else {
                        println!("Nieprawidłowe ID myszy.");
                    }
                }

                "remove" if args.len() == 2 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        state.data.active_mice.remove(&id);
                        state.axes.remove(&id);
                        println!("Usunięto konfigurację myszy {id}.");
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
                                println!("Zmieniono mapowanie myszy {id}.");
                            } else {
                                println!("Nie znaleziono myszy {id}.");
                            }
                        } else {
                            println!("Nieprawidłowa oś. Użyj LX, LY, RX, RY, LT, RT lub NONE.");
                        }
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
                                    println!("Zmieniono czułość myszy {id}.");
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
                                println!("Ustawiono spring {:.2} dla myszy {id} (0 = wyłączony).", config.spring);
                            }
                        }
                    }
                }

                "btn" if args.len() == 3 => {
                    if let Ok(id) = args[1].parse::<usize>() {
                        if let Some(config) = state.data.active_mice.get_mut(&id) {
                            let name = args[2].to_uppercase();
                            if name == "NONE" || button_mask(&name).is_some() {
                                config.reset_btn = name;
                                println!("Ustawiono przycisk resetu myszy {id}.");
                            } else {
                                println!("Nieprawidłowy przycisk. Użyj LEFT, RIGHT, MIDDLE, X1, X2 lub NONE.");
                            }
                        }
                    }
                }

                "reset" | "0" => {
                    for axes in state.axes.values_mut() {
                        *axes = [0.0; 6];
                    }
                    send_pad(&mut state);
                    println!("Wyzerowano osie.");
                }

                "save" => {
                    save(&state.data, &state.config_path);
                    println!("Konfiguracja zapisana.");
                }

                "preset" if args.len() == 3 => {
                    match args[1] {
                        "save" => {
                            let current_mice = state.data.active_mice.clone();
                            state.data.presets.insert(args[2].to_string(), current_mice);
                            println!("Preset zapisany.");
                        }
                        "load" => {
                            if let Some(preset) = state.data.presets.get(args[2]).cloned() {
                                state.data.active_mice = preset;
                                state.axes.clear();

                                let ids: Vec<_> =
                                    state.data.active_mice.keys().copied().collect();

                                for id in ids {
                                    state.axes.insert(id, [0.0; 6]);
                                }

                                send_pad(&mut state);
                                println!("Preset wczytany.");
                            } else {
                                println!("Nie znaleziono presetu.");
                            }
                        }
                        _ => println!("Użycie: preset save/load <nazwa>"),
                    }
                }

                "help" => {
                    println!("Komendy:");
                    println!("list");
                    println!("add <id>");
                    println!("remove <id>");
                    println!("bind <id> <ośX> <ośY>");
                    println!("sens <id> <X> <Y>");
                    println!("spring <id> <0.0-0.95>");
                    println!("btn <id> <LEFT|RIGHT|MIDDLE|X1|X2|NONE>");
                    println!("reset");
                    println!("preset save <nazwa>");
                    println!("preset load <nazwa>");
                    println!("save");
                    println!("quit");
                }

                "quit" | "exit" => {
                    println!("Zamykanie programu...");
                    shutdown(&mut state);
                    std::process::exit(0);
                }

                _ => println!("Nieznana komenda. Wpisz help."),
            }
        }
    });

    unsafe {
        let instance = match GetModuleHandleW(None) {
            Ok(module) => module,
            Err(e) => {
                eprintln!("Nie można pobrać uchwytu modułu: {e}");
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
            eprintln!("Nie udało się zarejestrować klasy okna.");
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
                eprintln!("Nie udało się utworzyć okna Raw Input: {e}");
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
            eprintln!("Nie udało się zarejestrować myszy: {e}");
            fail_shutdown(&shared);
            return;
        }

        SetTimer(hwnd, SPRING_TIMER_ID, SPRING_TICK_MS, None);

        println!("Raw Input aktywny. Wpisz help.");

        let mut msg = MSG::default();

        while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    fail_shutdown(&shared);
    println!("Program zakończony.");
}
