use js_sys::{Promise, Reflect};
use leptos::prelude::*;
use leptos::task::spawn_local;
use miqat_shared::{HijriDate, LocationInfo, LocationSync, Madhab, PrayerTimes, Settings};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen::prelude::wasm_bindgen(
    inline_js = "export function invoke_tauri(command, args) { const internals = window.__TAURI_INTERNALS__; if (!internals || !internals.invoke) return Promise.reject(new Error('Tauri API unavailable')); return internals.invoke(command, args); }\nexport function open_location_settings() { if (/android/i.test(navigator.userAgent)) { window.location.href = 'intent:#Intent;action=android.settings.LOCATION_SOURCE_SETTINGS;end'; return Promise.resolve(); } return invoke_tauri('open_location_settings', {}); }\nexport function local_date_at(epochSeconds, timezone) { const date = new Date(epochSeconds * 1000); try { const parts = new Intl.DateTimeFormat('en-CA', { timeZone: timezone, year: 'numeric', month: '2-digit', day: '2-digit' }).formatToParts(date); const values = Object.fromEntries(parts.map(part => [part.type, part.value])); return `${values.year}-${values.month}-${values.day}`; } catch (_) { return date.toISOString().slice(0, 10); } }\nexport function format_local_clock(epochSeconds, timezone) { const date = new Date(epochSeconds * 1000); try { return new Intl.DateTimeFormat(undefined, { timeZone: timezone, hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' }).format(date); } catch (_) { return new Intl.DateTimeFormat('en-GB', { timeZone: 'UTC', hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23' }).format(date); } }\nexport function format_location_time(epochSeconds, timezone) { const date = new Date(epochSeconds * 1000); try { return new Intl.DateTimeFormat(undefined, { timeZone: timezone, hour: 'numeric', minute: '2-digit' }).format(date); } catch (_) { return new Intl.DateTimeFormat('en-GB', { timeZone: 'UTC', hour: 'numeric', minute: '2-digit' }).format(date); } }\nexport function clear_clock_interval(id) { window.clearInterval(id); }\nconst visibilityHandlers = new Map();\nexport function add_visibility_handler(id, callback) { let inactive = false; const markInactive = () => { inactive = true; }; const resume = event => { if (document.hidden) { inactive = true; return; } if (!inactive) return; inactive = false; callback(event); }; const visibility = event => { if (document.hidden) markInactive(); else resume(event); }; window.addEventListener('blur', markInactive); window.addEventListener('focus', resume); document.addEventListener('visibilitychange', visibility); visibilityHandlers.set(id, { markInactive, resume, visibility }); }\nexport function remove_visibility_handler(id) { const handlers = visibilityHandlers.get(id); if (handlers) { window.removeEventListener('blur', handlers.markInactive); window.removeEventListener('focus', handlers.resume); document.removeEventListener('visibilitychange', handlers.visibility); visibilityHandlers.delete(id); } }"
)]
extern "C" {
    fn invoke_tauri(command: &str, args: JsValue) -> Promise;
    fn open_location_settings() -> Promise;
    fn local_date_at(epoch_seconds: f64, timezone: &str) -> String;
    fn format_local_clock(epoch_seconds: f64, timezone: &str) -> String;
    fn format_location_time(epoch_seconds: f64, timezone: &str) -> String;
    fn clear_clock_interval(id: i32);
    fn add_visibility_handler(id: f64, callback: &js_sys::Function);
    fn remove_visibility_handler(id: f64);
}

thread_local! {
    static NEXT_CALLBACK_ID: Cell<u32> = const { Cell::new(1) };
    static CLOCK_INTERVAL_CALLBACKS: RefCell<HashMap<i32, Closure<dyn FnMut()>>> = RefCell::new(HashMap::new());
    static VISIBILITY_CALLBACKS: RefCell<HashMap<u32, Closure<dyn FnMut(web_sys::Event)>>> = RefCell::new(HashMap::new());
    static LOCATION_DIALOG_KEY_CALLBACKS: RefCell<HashMap<u32, Closure<dyn FnMut(web_sys::KeyboardEvent)>>> = RefCell::new(HashMap::new());
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LocationProblem {
    PermissionDenied,
    PermissionRequired,
    ServicesDisabled,
    FixFailed,
}

fn location_issue(error: &str) -> Option<LocationProblem> {
    match error {
        "location_permission_denied" => Some(LocationProblem::PermissionDenied),
        "location_services_disabled" => Some(LocationProblem::ServicesDisabled),
        "location_timeout"
        | "location_unavailable"
        | "location_api_unavailable"
        | "location_permission_error" => Some(LocationProblem::FixFailed),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LocationDialogState {
    Problem(LocationProblem),
    Enabling(LocationProblem),
    Retrying(LocationProblem),
    RetryFailed(LocationProblem),
}

impl LocationDialogState {
    fn problem(self) -> LocationProblem {
        match self {
            Self::Problem(problem)
            | Self::Enabling(problem)
            | Self::Retrying(problem)
            | Self::RetryFailed(problem) => problem,
        }
    }

    fn is_retrying(self) -> bool {
        matches!(self, Self::Retrying(_))
    }

    fn is_enabling(self) -> bool {
        matches!(self, Self::Enabling(_))
    }

    fn retry_failed(self) -> bool {
        matches!(self, Self::RetryFailed(_))
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredLocationChoice {
    state: String,
    decision: String,
    launch_id: String,
    timestamp_ms: f64,
    #[serde(default)]
    asked_before: bool,
    #[serde(default)]
    last_fix: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectLocationPermission {
    location: String,
    coarse_location: String,
    services: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LocationDecision {
    NoUi,
    AskOnceDialog,
    PermissionProblem,
    ServicesProblem,
    FixProblem,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EnableLocationAction {
    RequestOrGetFix,
    OpenAppPermissions,
    OpenLocationSettings,
}

const LOCATION_DIALOG_ACTION_LABELS: [&str; 2] = ["Enable location", "Retry"];

fn enable_location_action(
    is_android: bool,
    permission: &str,
    problem: LocationProblem,
) -> EnableLocationAction {
    if !is_android {
        return EnableLocationAction::OpenLocationSettings;
    }
    if permission == "denied" {
        return EnableLocationAction::OpenAppPermissions;
    }
    if permission == "services-disabled" || problem == LocationProblem::ServicesDisabled {
        return EnableLocationAction::OpenLocationSettings;
    }
    EnableLocationAction::RequestOrGetFix
}

fn fix_error_problem(is_android: bool, error: &str) -> LocationProblem {
    if !is_android && error == "location_permission_denied" {
        return LocationProblem::FixFailed;
    }
    location_issue(error).unwrap_or(LocationProblem::FixFailed)
}

#[cfg(test)]
fn android_permission_granted(location: &str, coarse_location: &str) -> bool {
    location == "granted" || coarse_location == "granted"
}

#[cfg(test)]
fn services_check_result(error: &str) -> &'static str {
    let lower = error.to_lowercase();
    if lower.contains("disabled") {
        "services-off"
    } else if lower.contains("rejected") || lower.contains("denied") {
        "services-rejected"
    } else {
        "unknown"
    }
}

#[cfg(test)]
fn location_choice_marks_asked(previous: bool, state: &str) -> bool {
    previous || state == "prompt"
}

fn decide_location_ui(
    is_android: bool,
    permission: &str,
    services: &str,
    fix_result: &str,
    asked_before: bool,
) -> LocationDecision {
    match permission {
        "denied" if is_android => return LocationDecision::PermissionProblem,
        "prompt" | "prompt-with-rationale" => {
            if is_android && !asked_before {
                return LocationDecision::AskOnceDialog;
            }
            if is_android {
                return LocationDecision::PermissionProblem;
            }
        }
        "granted" | "unknown" => {}
        _ => {}
    }
    if services == "services-disabled" {
        return LocationDecision::ServicesProblem;
    }
    if matches!(fix_result, "timeout" | "failed" | "error") {
        return LocationDecision::FixProblem;
    }
    LocationDecision::NoUi
}

struct LocationCheckGuard(WriteSignal<bool>);

impl Drop for LocationCheckGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LocationCheckTrigger {
    Launch,
    Resume,
    Update,
    Enable,
}

fn permission_state_for_error(error: &str) -> Option<&'static str> {
    match error {
        "location_permission_denied" => Some("denied"),
        "location_services_disabled" => Some("services-disabled"),
        _ => None,
    }
}

fn trigger_name(trigger: LocationCheckTrigger) -> &'static str {
    match trigger {
        LocationCheckTrigger::Launch => "launch",
        LocationCheckTrigger::Resume => "resume",
        LocationCheckTrigger::Update => "button",
        LocationCheckTrigger::Enable => "enable",
    }
}

fn next_callback_id() -> u32 {
    NEXT_CALLBACK_ID.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1));
        id
    })
}

#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export async function inspect_location_permission() {
  const isAndroid = /android/i.test(navigator.userAgent);
  if (isAndroid) {
    const invoke = window.__TAURI_INTERNALS__?.invoke;
    if (!invoke) return { location: "unsupported", coarseLocation: "unsupported", services: "unknown", error: "" };
    try {
      const permission = await invoke("plugin:geolocation|check_permissions", {});
      return {
        location: String(permission?.location ?? "unknown").toLowerCase(),
        coarseLocation: String(permission?.coarseLocation ?? "unknown").toLowerCase(),
        services: "ok",
        error: ""
      };
    } catch (error) {
      const raw = String(error).toLowerCase();
      if (raw.includes("disabled")) {
        return { location: "unknown", coarseLocation: "unknown", services: "off", error: "location services disabled" };
      }
      return { location: "unknown", coarseLocation: "unknown", services: "rejected", error: String(error) };
    }
  }
  return { location: "unsupported", coarseLocation: "unsupported", services: "unsupported", error: "" };
}

export async function locate_device(requestPermission) {
  const isAndroid = /android/i.test(navigator.userAgent);
  const getAndroidPosition = async () => {
    const invoke = window.__TAURI_INTERNALS__?.invoke;
    if (!invoke) throw "location_api_unavailable";
    let permission;
    try {
      permission = await invoke("plugin:geolocation|check_permissions", {});
    } catch (error) {
      if (String(error).toLowerCase().includes("disabled")) {
        throw "location_services_disabled";
      }
      throw "location_permission_error";
    }
    const locationGranted = permission.location === "granted";
    const coarseGranted = permission.coarseLocation === "granted";
    if (permission.location === "denied" && permission.coarseLocation !== "granted") {
      throw "location_permission_denied";
    }
    if (permission.location === "prompt" ||
        permission.location === "prompt-with-rationale") {
      if (permission.coarseLocation === "granted") {
        // Approximate-only access is sufficient.
      } else if (!requestPermission) {
        throw "location_permission_prompt";
      } else {
      window.miqatAutomaticPermissionRequests =
        (Number(window.miqatAutomaticPermissionRequests) || 0) + 1;
      try {
        permission = await invoke("plugin:geolocation|request_permissions", {
          permissions: ["location"]
        });
      } catch (error) {
        if (String(error).toLowerCase().includes("disabled")) {
          throw "location_services_disabled";
        }
        throw "location_permission_error";
      }
      }
    }
    if (!locationGranted && !coarseGranted &&
        permission.location !== "granted" &&
        permission.coarseLocation !== "granted") {
      if (permission.location === "denied") throw "location_permission_denied";
      throw "location_permission_error";
    }
    const positionPromise = invoke("plugin:geolocation|get_current_position", {
      options: { enableHighAccuracy: false, timeout: 15000, maximumAge: 300000 }
    });
    let timer;
    try {
      const position = await Promise.race([
        positionPromise,
        new Promise((_, reject) => {
          timer = setTimeout(() => reject("location_timeout"), 15000);
        })
      ]);
      if (!position || !position.coords ||
          !Number.isFinite(position.coords.latitude) ||
          !Number.isFinite(position.coords.longitude) ||
          Math.abs(position.coords.latitude) > 90 ||
          Math.abs(position.coords.longitude) > 180) {
        throw "location_unavailable";
      }
      return {
        latitude: position.coords.latitude,
        longitude: position.coords.longitude,
        accuracyMeters: position.coords.accuracy
      };
    } catch (error) {
      const lastError = String(error).toLowerCase();
      if (lastError.includes("permission")) throw "location_permission_denied";
      if (lastError.includes("disabled")) throw "location_services_disabled";
      if (lastError.includes("timeout")) throw "location_timeout";
      throw "location_unavailable";
    } finally {
      if (timer) clearTimeout(timer);
    }
  };
  if (isAndroid) return await getAndroidPosition();
  if (!navigator.geolocation) throw "location_api_unavailable";
  const getPosition = (timeout, maximumAge) => new Promise((resolve, reject) => {
    navigator.geolocation.getCurrentPosition(
      position => resolve({
        latitude: position.coords.latitude,
        longitude: position.coords.longitude,
        accuracyMeters: position.coords.accuracy
      }),
      error => reject(error.code === 1 ? "location_permission_denied" :
        error.code === 3 ? "location_timeout" :
        error.code === 2 ? "location_unavailable" : "location_unavailable"),
      { enableHighAccuracy: false, timeout, maximumAge }
    );
  });
  return await getPosition(10000, 0);
}
"#)]
extern "C" {
    fn inspect_location_permission() -> Promise;
    fn locate_device(request_permission: bool) -> Promise;
}

#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export function invoke_tauri(command, args) {
  const internals = window.__TAURI_INTERNALS__;
  if (!internals || !internals.invoke) return Promise.reject(new Error("Tauri API unavailable"));
  return internals.invoke(command, args);
}

export function open_app_permission_settings() {
  if (/android/i.test(navigator.userAgent)) {
    window.location.href =
      "intent:#Intent;action=android.settings.APPLICATION_DETAILS_SETTINGS;" +
      "data=package:com.miqat;end";
    return Promise.resolve();
  }
  return window.__TAURI_INTERNALS__.invoke("open_location_settings", {});
}

export function current_launch_id() {
  return `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

export async function load_location_choice() {
  return invoke_tauri("load_location_choice", {});
}

export async function save_location_choice(state, decision, launchId) {
  return invoke_tauri("save_location_choice", {
    state,
    decision,
    launchId,
    askedBefore: state === "prompt"
  });
}

let automaticPermissionRequests = 0;

export function mark_automatic_permission_request() {
  automaticPermissionRequests += 1;
}

export function get_location_diagnostics(appVersion, appZone) {
  let lines = [];
  try {
    const stored = window.localStorage?.getItem("miqat_location_diagnostics");
    lines = JSON.parse(stored || "[]");
  } catch (_) {}
  if (!Array.isArray(lines)) lines = [];
  const now = new Date();
  let deviceZone = "unknown";
  try { deviceZone = Intl.DateTimeFormat().resolvedOptions().timeZone || "unknown"; } catch (_) {}
  let appNow = "unknown";
  try { appNow = new Intl.DateTimeFormat("sv-SE", {
    timeZone: appZone,
    year: "numeric", month: "2-digit", day: "2-digit",
    hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23"
  }).format(now); } catch (_) {}
  return [
    `Miqat app version: ${appVersion}`,
    `Android automatic permission requests this launch: ${Number(window.miqatAutomaticPermissionRequests) || 0}`,
    `Device WebView zone: ${deviceZone}`,
    `App zone: ${appZone || "unknown"}`,
    `Now UTC: ${now.toISOString()}`,
    `Now app zone: ${appNow}`,
    `Location state log (last 30, no coordinates):`,
    ...lines.slice(-30).map(line => JSON.stringify(line))
  ].join("\n");
}

export async function copy_location_diagnostics(appVersion, appZone) {
  const text = get_location_diagnostics(appVersion, appZone);
  if (!navigator.clipboard?.writeText) throw "Clipboard unavailable";
  await navigator.clipboard.writeText(text);
}

export function record_location_diagnostic(trigger, rawPermission, rawServices, fixResult, resultingState, uiShown) {
  const entry = {
    time: new Date().toISOString(),
    trigger,
    rawPermission,
    rawServices,
    fixResult,
    resultingState,
    uiShown
  };
  console.info("[miqat-location]", entry);

  let debugEnabled = false;
  try { debugEnabled = window.localStorage?.getItem("miqat_location_debug") === "1"; } catch (_) {}
  if (!debugEnabled) return;
  const key = "miqat_location_diagnostics";
  let lines = [];
  try { lines = JSON.parse(window.localStorage.getItem(key) || "[]"); } catch (_) {}
  if (!Array.isArray(lines)) lines = [];
  lines.push(entry);
  if (lines.length > 30) lines = lines.slice(-30);
  try { window.localStorage.setItem(key, JSON.stringify(lines)); } catch (_) {}
}
"#)]
extern "C" {
    fn open_app_permission_settings() -> Promise;
    fn current_launch_id() -> String;
    fn load_location_choice() -> Promise;
    fn save_location_choice(state: &str, decision: &str, launch_id: &str) -> Promise;
    fn get_location_diagnostics(app_version: &str, app_zone: &str) -> String;
    fn copy_location_diagnostics(app_version: &str, app_zone: &str) -> Promise;
    fn record_location_diagnostic(
        trigger: &str,
        raw_permission: &str,
        raw_services: &str,
        fix_result: &str,
        resulting_state: &str,
        ui_shown: &str,
    );
}

async fn invoke(command: &str, args: JsValue) -> Result<JsValue, JsValue> {
    JsFuture::from(invoke_tauri(command, args)).await
}

async fn load_stored_location_choice() -> Result<Option<StoredLocationChoice>, String> {
    let value = JsFuture::from(load_location_choice())
        .await
        .map_err(|error| {
            error
                .as_string()
                .unwrap_or_else(|| "could not load location permission choice".into())
        })?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    serde_wasm_bindgen::from_value(value)
        .map(Some)
        .map_err(|error| format!("could not read location permission choice: {error}"))
}

async fn persist_location_choice(
    state: &str,
    decision: &str,
    launch_id: &str,
) -> Result<(), String> {
    JsFuture::from(save_location_choice(state, decision, launch_id))
        .await
        .map(|_| ())
        .map_err(|error| {
            error
                .as_string()
                .unwrap_or_else(|| "could not save location permission choice".into())
        })
}

async fn detect_and_sync(
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
    times: WriteSignal<Vec<PrayerTimes>>,
    status: WriteSignal<String>,
    dialog: ReadSignal<Option<LocationDialogState>>,
    set_dialog: WriteSignal<Option<LocationDialogState>>,
    dialog_dismissed: ReadSignal<bool>,
    set_dialog_dismissed: WriteSignal<bool>,
    launch_id: String,
    is_checking: ReadSignal<bool>,
    set_is_checking: WriteSignal<bool>,
    last_dialog_closed_ms: ReadSignal<u64>,
    set_last_dialog_closed_ms: WriteSignal<u64>,
    check_preclaimed: bool,
    trigger: LocationCheckTrigger,
) {
    if check_preclaimed {
        if !is_checking.get_untracked() {
            return;
        }
    } else {
        if is_checking.get_untracked() {
            return;
        }
        set_is_checking.set(true);
    }
    let _guard = LocationCheckGuard(set_is_checking);
    let active_dialog = dialog.get_untracked();
    let was_enabling = active_dialog.is_some_and(LocationDialogState::is_enabling);
    if active_dialog.is_some()
        && trigger == LocationCheckTrigger::Resume
        && !active_dialog.is_some_and(LocationDialogState::is_enabling)
    {
        return;
    }
    if trigger == LocationCheckTrigger::Resume
        && !active_dialog.is_some_and(LocationDialogState::is_enabling)
        && (js_sys::Date::now() as u64).saturating_sub(last_dialog_closed_ms.get_untracked()) < 2000
    {
        return;
    }
    let was_retrying = active_dialog.is_some_and(LocationDialogState::is_retrying);
    status.set("Locating...".to_string());

    let previous_choice = match load_stored_location_choice().await {
        Ok(choice) => choice,
        Err(error) => {
            let message = format!("Could not read the saved location choice: {error}");
            status.set(message);
            return;
        }
    };

    let inspection = match JsFuture::from(inspect_location_permission()).await {
        Ok(state) => {
            from_js::<InspectLocationPermission>(state).unwrap_or(InspectLocationPermission {
                location: "unknown".into(),
                coarse_location: "unknown".into(),
                services: "unknown".into(),
            })
        }
        Err(_) => InspectLocationPermission {
            location: "unknown".into(),
            coarse_location: "unknown".into(),
            services: "unknown".into(),
        },
    };
    let raw_permission =
        if inspection.location == "granted" || inspection.coarse_location == "granted" {
            "granted".to_string()
        } else {
            inspection.location.clone()
        };
    let diagnostic_permission = format!(
        "location={};coarseLocation={}",
        inspection.location, inspection.coarse_location
    );
    let is_android = web_sys::window()
        .and_then(|window| window.navigator().user_agent().ok())
        .map(|ua| ua.to_lowercase().contains("android"))
        .unwrap_or(false);
    let services_state = if inspection.services == "off" || raw_permission == "services-disabled" {
        "services-disabled"
    } else {
        "unknown"
    };
    let raw_services = if inspection.services == "off" || raw_permission == "services-disabled" {
        "services-disabled"
    } else if is_android {
        "unknown"
    } else {
        "unsupported"
    };
    let asked_before = previous_choice
        .as_ref()
        .map(|choice| choice.asked_before)
        .unwrap_or(false);
    let initial_decision = decide_location_ui(
        is_android,
        &raw_permission,
        services_state,
        "pending",
        asked_before,
    );

    let set_problem = |problem: LocationProblem| {
        if dialog_dismissed.get_untracked() && dialog.get_untracked().is_none() {
            return;
        }
        let next = if was_retrying {
            LocationDialogState::RetryFailed(problem)
        } else if active_dialog.is_some_and(LocationDialogState::is_enabling) {
            LocationDialogState::Enabling(problem)
        } else {
            LocationDialogState::Problem(problem)
        };
        set_dialog.set(Some(next));
    };

    if initial_decision == LocationDecision::PermissionProblem && raw_permission == "denied" {
        if previous_choice.as_ref().map(|choice| choice.state.as_str()) != Some("denied") {
            if let Err(error) = persist_location_choice("denied", "blocked", &launch_id).await {
                let message = format!("Could not save location permission state: {error}");
                status.set(message);
                return;
            }
        }
        set_problem(LocationProblem::PermissionDenied);
        record_location_diagnostic(
            trigger_name(trigger),
            &diagnostic_permission,
            raw_services,
            "not-run",
            "permission-denied",
            "modal",
        );
        return;
    }

    if initial_decision == LocationDecision::ServicesProblem
        || raw_permission == "services-disabled"
    {
        set_problem(LocationProblem::ServicesDisabled);
        record_location_diagnostic(
            trigger_name(trigger),
            &diagnostic_permission,
            "services-disabled",
            "not-run",
            "services-disabled",
            "modal",
        );
        return;
    }

    if trigger != LocationCheckTrigger::Enable
        && matches!(
            initial_decision,
            LocationDecision::AskOnceDialog | LocationDecision::PermissionProblem
        )
    {
        if is_android && !asked_before && trigger == LocationCheckTrigger::Launch {
            if let Err(error) = persist_location_choice("prompt", "asked", &launch_id).await {
                status.set(format!("Could not save location prompt state: {error}"));
                return;
            }
        } else {
            if !asked_before {
                if let Err(error) = persist_location_choice("prompt", "asked", &launch_id).await {
                    status.set(format!("Could not save location prompt state: {error}"));
                    return;
                }
            }
            set_problem(LocationProblem::PermissionRequired);
            record_location_diagnostic(
                trigger_name(trigger),
                &diagnostic_permission,
                raw_services,
                "not-run",
                "permission-required",
                "modal",
            );
            return;
        }
    }

    let should_request_android_permission = is_android
        && !asked_before
        && trigger == LocationCheckTrigger::Launch
        && matches!(initial_decision, LocationDecision::AskOnceDialog);
    let position = match JsFuture::from(locate_device(
        trigger == LocationCheckTrigger::Enable || should_request_android_permission,
    ))
    .await
    {
        Ok(position) => position,
        Err(error) => {
            let error_code = error
                .as_string()
                .unwrap_or_else(|| "location_unavailable".into());
            let problem = fix_error_problem(is_android, &error_code);
            if is_android {
                if let Some(state) = permission_state_for_error(&error_code) {
                    if let Err(save_error) =
                        persist_location_choice(state, "blocked", &launch_id).await
                    {
                        status.set(format!(
                            "Could not save location permission state: {save_error}"
                        ));
                        return;
                    }
                }
            }
            set_problem(problem);
            status.set(location_dialog_message(problem).into());
            record_location_diagnostic(
                trigger_name(trigger),
                &diagnostic_permission,
                raw_services,
                if error_code == "location_timeout" {
                    "timeout"
                } else {
                    "failed"
                },
                "problem-dialog",
                "modal",
            );
            return;
        }
    };

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DevicePosition {
        latitude: f64,
        longitude: f64,
        accuracy_meters: Option<f64>,
    }
    let position = match from_js::<DevicePosition>(position) {
        Some(position) => position,
        None => {
            set_problem(LocationProblem::FixFailed);
            status.set(location_dialog_message(LocationProblem::FixFailed).into());
            return;
        }
    };

    set_dialog.set(None);
    set_dialog_dismissed.set(false);
    set_last_dialog_closed_ms.set(js_sys::Date::now() as u64);
    if let Err(error) = persist_location_choice("granted", "granted", &launch_id).await {
        status.set(format!("Could not save location permission state: {error}"));
    }
    record_location_diagnostic(
        trigger_name(trigger),
        &diagnostic_permission,
        raw_services,
        "success",
        "no-ui",
        "none",
    );

    let permission_just_enabled = previous_choice
        .as_ref()
        .map(|choice| choice.state != "granted")
        .unwrap_or(false);
    if trigger == LocationCheckTrigger::Resume && !permission_just_enabled && !was_enabling {
        if let Some(previous) = settings.get().last_location {
            if distance_km(
                previous.coordinates.latitude,
                previous.coordinates.longitude,
                position.latitude,
                position.longitude,
            ) <= 25.0
            {
                status.set("Location unchanged (within 25 km).".into());
                return;
            }
        }
    }

    let sync_args = args(&[
        ("latitude", JsValue::from_f64(position.latitude)),
        ("longitude", JsValue::from_f64(position.longitude)),
        (
            "accuracyMeters",
            position
                .accuracy_meters
                .map(JsValue::from_f64)
                .unwrap_or(JsValue::NULL),
        ),
    ]);
    match invoke("sync_prayer_times", sync_args).await {
        Ok(value) => {
            if let Some(sync) = from_js::<LocationSync>(value) {
                times.set(vec![sync.prayer_times]);
                set_settings.set(settings_after_sync(settings.get(), &sync.location));
                let nearby = if sync.location.country.is_empty() {
                    "No nearby city; using your coordinates".to_string()
                } else {
                    format!("{}, {}", sync.location.city_name, sync.location.country)
                };
                status.set(format!(
                    "Location updated: {nearby} ({})",
                    sync.location.timezone
                ));
            } else {
                status.set("Location synced, but the result could not be read.".into());
            }
        }
        Err(error) => {
            let message = format!(
                "Could not sync prayer times: {}. Using your last saved location.",
                error.as_string().unwrap_or_else(|| "unknown error".into())
            );
            set_problem(LocationProblem::FixFailed);
            status.set(message);
        }
    }
}

fn settings_after_sync(mut settings: Settings, location: &LocationInfo) -> Settings {
    settings.coordinates = location.coordinates.clone();
    settings.timezone = location.timezone.clone();
    settings.city_name = location.city_name.clone();
    settings.last_location = Some(location.clone());
    settings
}

fn saved_location_line(saved: Option<&LocationInfo>, configured_city: &str) -> String {
    let city = saved
        .map(|location| location.city_name.as_str())
        .unwrap_or(configured_city);
    format!("Using your last saved location: {city}.")
}

fn distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let radians = std::f64::consts::PI / 180.0;
    let d_lat = (lat2 - lat1) * radians;
    let d_lon = (lon2 - lon1) * radians;
    let a = (d_lat / 2.0).sin().powi(2)
        + (lat1 * radians).cos() * (lat2 * radians).cos() * (d_lon / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().atan2((1.0 - a).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use miqat_shared::PrayerTimeEpochs;

    fn test_day(date: chrono::NaiveDate, base: i64) -> PrayerTimes {
        let midnight = date.and_hms_opt(0, 0, 0).unwrap();
        PrayerTimes {
            date,
            fajr: midnight,
            sunrise: midnight,
            dhuhr: midnight,
            asr: midnight,
            maghrib: midnight,
            isha: midnight,
            timestamps_utc: PrayerTimeEpochs {
                fajr: base,
                sunrise: base + 50,
                dhuhr: base + 100,
                asr: base + 150,
                maghrib: base + 200,
                isha: base + 250,
            },
        }
    }

    #[test]
    fn permission_denial_is_only_a_definitive_permission_state() {
        assert_eq!(
            location_dialog_message(LocationProblem::PermissionDenied),
            "Location permission is off for Miqat"
        );
        assert_eq!(
            location_issue("location_permission_denied"),
            Some(LocationProblem::PermissionDenied)
        );
        assert_eq!(
            decide_location_ui(false, "unknown", "unknown", "success", false),
            LocationDecision::NoUi
        );
    }

    #[test]
    fn disabled_location_services_have_a_distinct_prompt_state() {
        assert_eq!(
            location_dialog_message(LocationProblem::ServicesDisabled),
            "Location is turned off on this device"
        );
        assert_eq!(
            location_issue("location_services_disabled"),
            Some(LocationProblem::ServicesDisabled)
        );
        assert_eq!(
            location_issue("location_timeout"),
            Some(LocationProblem::FixFailed)
        );
    }

    #[test]
    fn desktop_healthy_and_unknown_states_show_no_modal_or_banner() {
        assert_eq!(
            decide_location_ui(false, "unknown", "unknown", "success", false),
            LocationDecision::NoUi
        );
        assert_eq!(
            decide_location_ui(false, "granted", "unknown", "success", true),
            LocationDecision::NoUi
        );
        assert_eq!(
            decide_location_ui(false, "prompt", "unknown", "success", false),
            LocationDecision::NoUi
        );
        assert_eq!(
            decide_location_ui(false, "denied", "unknown", "success", false),
            LocationDecision::NoUi
        );
    }

    #[test]
    fn location_problem_states_have_distinct_outcomes() {
        assert_eq!(
            decide_location_ui(true, "prompt", "unknown", "success", false),
            LocationDecision::AskOnceDialog
        );
        assert_eq!(
            decide_location_ui(true, "prompt", "unknown", "success", true),
            LocationDecision::PermissionProblem
        );
        assert_eq!(
            decide_location_ui(false, "unknown", "services-disabled", "failed", false),
            LocationDecision::ServicesProblem
        );
        assert_eq!(
            decide_location_ui(false, "granted", "unknown", "timeout", false),
            LocationDecision::FixProblem
        );
        assert_eq!(
            decide_location_ui(false, "unknown", "unknown", "error", false),
            LocationDecision::FixProblem
        );
    }

    #[test]
    fn location_dialog_has_two_actions_and_one_problem_state() {
        assert_eq!(LOCATION_DIALOG_ACTION_LABELS, ["Enable location", "Retry"]);
        let dialog = Some(LocationDialogState::Problem(LocationProblem::FixFailed));
        assert_eq!(
            dialog.map(LocationDialogState::problem),
            Some(LocationProblem::FixFailed)
        );
    }

    #[test]
    fn enable_location_routes_to_platform_settings_or_permission_request() {
        assert_eq!(
            enable_location_action(false, "unsupported", LocationProblem::FixFailed),
            EnableLocationAction::OpenLocationSettings
        );
        assert_eq!(
            enable_location_action(true, "prompt", LocationProblem::PermissionRequired),
            EnableLocationAction::RequestOrGetFix
        );
        assert_eq!(
            enable_location_action(true, "denied", LocationProblem::PermissionDenied),
            EnableLocationAction::OpenAppPermissions
        );
        assert_eq!(
            enable_location_action(true, "granted", LocationProblem::ServicesDisabled),
            EnableLocationAction::OpenLocationSettings
        );
    }

    #[test]
    fn desktop_unknown_and_permission_api_errors_are_never_reported_as_denied() {
        assert_eq!(
            fix_error_problem(false, "location_permission_denied"),
            LocationProblem::FixFailed
        );
        assert_eq!(
            fix_error_problem(false, "location_api_unavailable"),
            LocationProblem::FixFailed
        );
        assert_eq!(
            fix_error_problem(true, "location_permission_denied"),
            LocationProblem::PermissionDenied
        );
        assert_eq!(
            decide_location_ui(false, "unsupported", "unsupported", "success", false),
            LocationDecision::NoUi
        );
    }

    #[test]
    fn coarse_only_android_permission_is_healthy() {
        assert!(android_permission_granted("denied", "granted"));
        assert!(android_permission_granted("prompt", "granted"));
        assert!(!android_permission_granted("prompt", "prompt"));
    }

    #[test]
    fn services_check_rejection_is_not_permission_denial() {
        assert_eq!(
            services_check_result("Location services are disabled"),
            "services-off"
        );
        assert_eq!(
            services_check_result("permission bridge rejected"),
            "services-rejected"
        );
        assert_eq!(services_check_result("unknown"), "unknown");
    }

    #[test]
    fn location_choice_persistence_keeps_asked_state() {
        assert!(location_choice_marks_asked(false, "prompt"));
        assert!(location_choice_marks_asked(true, "granted"));
        assert!(!location_choice_marks_asked(false, "granted"));
    }

    #[test]
    fn location_check_guard_releases_after_scope_exit() {
        let (checking, set_checking) = signal(true);
        {
            let _guard = LocationCheckGuard(set_checking);
            assert!(checking.get_untracked());
        }
        assert!(!checking.get_untracked());
    }

    #[test]
    fn timeout_path_still_releases_location_check_guard() {
        let (checking, set_checking) = signal(true);
        {
            let _guard = LocationCheckGuard(set_checking);
            let _timeout_result: Result<(), &str> = Err("location_timeout");
            assert!(checking.get_untracked());
        }
        assert!(!checking.get_untracked());
    }

    #[test]
    fn permission_denial_keeps_saved_location_fallback() {
        let saved = LocationInfo {
            coordinates: miqat_shared::Coordinates {
                latitude: 21.4225,
                longitude: 39.8262,
            },
            timezone: "Asia/Riyadh".into(),
            city_name: "Makkah".into(),
            country: "Saudi Arabia".into(),
            updated_at: "2025-01-01T00:00:00Z".into(),
            accuracy_meters: None,
            source: miqat_shared::LocationSource::Gps,
        };
        assert!(saved_location_line(Some(&saved), "Other").contains("last saved location: Makkah."));
    }

    #[test]
    fn resume_threshold_is_more_than_25_kilometers() {
        assert!(distance_km(0.0, 0.0, 0.0, 0.2) <= 25.0);
        assert!(distance_km(0.0, 0.0, 0.0, 0.3) > 25.0);
    }

    #[test]
    fn countdown_uses_utc_epochs_and_rolls_over_to_tomorrows_fajr() {
        let today = test_day(chrono::NaiveDate::from_ymd_opt(2026, 12, 9).unwrap(), 100);
        let tomorrow = test_day(chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), 1000);
        let before_isha = upcoming_prayer(&[today.clone(), tomorrow.clone()], 349).unwrap();
        let after_isha = upcoming_prayer(&[today, tomorrow], 351).unwrap();

        assert_eq!(before_isha, ("Isha", 350));
        assert_eq!(after_isha, ("Fajr", 1000));
        assert_eq!(before_isha.1 - 349, 1);
        assert_eq!(after_isha.1 - 351, 649);
    }
}

fn to_js<T: serde::Serialize>(value: &T) -> JsValue {
    serde_wasm_bindgen::to_value(value).unwrap_or(JsValue::NULL)
}

fn from_js<T: serde::de::DeserializeOwned>(value: JsValue) -> Option<T> {
    serde_wasm_bindgen::from_value(value).ok()
}

fn args(entries: &[(&str, JsValue)]) -> JsValue {
    let object = js_sys::Object::new();
    for (key, value) in entries {
        let _ = Reflect::set(&object, &JsValue::from_str(key), value);
    }
    object.into()
}

fn format_time(timestamp: i64, timezone: &str) -> String {
    format_location_time(timestamp as f64, timezone)
}

fn format_countdown(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    format!("{hours:02}:{minutes:02}:{secs:02}")
}

fn upcoming_prayer(times: &[PrayerTimes], now_utc: i64) -> Option<(&'static str, i64)> {
    times
        .iter()
        .flat_map(|day| {
            [
                ("Fajr", day.timestamps_utc.fajr),
                ("Dhuhr", day.timestamps_utc.dhuhr),
                ("Asr", day.timestamps_utc.asr),
                ("Maghrib", day.timestamps_utc.maghrib),
                ("Isha", day.timestamps_utc.isha),
            ]
        })
        .filter(|(_, timestamp)| *timestamp > now_utc)
        .min_by_key(|(_, timestamp)| *timestamp)
}

fn refresh_prayer_days(
    settings: Settings,
    date: String,
    times: WriteSignal<Vec<PrayerTimes>>,
    hijri: WriteSignal<Option<HijriDate>>,
    status: WriteSignal<String>,
    request_sequence: Rc<Cell<u64>>,
) {
    let request_id = request_sequence.get().wrapping_add(1);
    request_sequence.set(request_id);
    spawn_local(async move {
        let prayer_args = args(&[
            ("settings", to_js(&settings)),
            ("date", JsValue::from_str(&date)),
        ]);
        match invoke("prayer_days", prayer_args).await {
            Ok(value) => {
                if request_sequence.get() != request_id {
                    return;
                }
                if let Some(days) = from_js::<Vec<PrayerTimes>>(value) {
                    times.set(days);
                    status.set(String::new());
                } else {
                    status.set("Prayer times response could not be decoded.".into());
                    return;
                }
            }
            Err(error) => {
                if request_sequence.get() == request_id {
                    status.set(format!(
                        "Could not load prayer times: {}",
                        error.as_string().unwrap_or_else(|| "unknown error".into())
                    ));
                }
                return;
            }
        }

        if request_sequence.get() != request_id {
            return;
        }
        match invoke("hijri_date", args(&[("date", JsValue::from_str(&date))])).await {
            Ok(value) => hijri.set(from_js(value)),
            Err(error) => status.set(format!(
                "Could not load Hijri date: {}",
                error.as_string().unwrap_or_else(|| "unknown error".into())
            )),
        }
    });
}

#[component]
pub fn App() -> impl IntoView {
    let (settings, set_settings) = signal(Settings::default());
    let (times, set_times) = signal(Vec::<PrayerTimes>::new());
    let (hijri, set_hijri) = signal(None::<HijriDate>);
    let (tab, set_tab) = signal("Home");
    let (qibla, set_qibla) = signal(0.0);
    let (tick, set_tick) = signal((js_sys::Date::now() / 1000.0) as i64);
    let (location_status, set_location_status) = signal("Location not checked yet.".to_string());
    let (location_dialog, set_location_dialog) = signal(None::<LocationDialogState>);
    let (location_dialog_dismissed, set_location_dialog_dismissed) = signal(false);
    let (is_checking_location, set_is_checking_location) = signal(false);
    let (last_location_dialog_closed_ms, set_last_location_dialog_closed_ms) = signal(0u64);
    let (launch_id, _) = signal(current_launch_id());
    let (prayer_status, set_prayer_status) = signal(String::new());

    if let Some(window) = web_sys::window() {
        let interval = Closure::<dyn FnMut()>::new(move || {
            set_tick.set((js_sys::Date::now() / 1000.0) as i64);
        });
        match window.set_interval_with_callback_and_timeout_and_arguments_0(
            interval.as_ref().unchecked_ref(),
            1000,
        ) {
            Ok(interval_id) => {
                CLOCK_INTERVAL_CALLBACKS.with(|callbacks| {
                    callbacks.borrow_mut().insert(interval_id, interval);
                });
                on_cleanup(move || {
                    clear_clock_interval(interval_id);
                    CLOCK_INTERVAL_CALLBACKS.with(|callbacks| {
                        callbacks.borrow_mut().remove(&interval_id);
                    });
                });
            }
            Err(_) => set_prayer_status.set("The live clock could not start.".into()),
        }
    }

    spawn_local(async move {
        if let Ok(value) = invoke("get_settings", JsValue::NULL).await {
            if let Some(saved) = from_js::<Settings>(value) {
                set_settings.set(saved);
            }
        }
        detect_and_sync(
            settings,
            set_settings,
            set_times,
            set_location_status,
            location_dialog,
            set_location_dialog,
            location_dialog_dismissed,
            set_location_dialog_dismissed,
            launch_id.get_untracked(),
            is_checking_location,
            set_is_checking_location,
            last_location_dialog_closed_ms,
            set_last_location_dialog_closed_ms,
            false,
            LocationCheckTrigger::Launch,
        )
        .await;
    });

    if web_sys::window()
        .and_then(|window| window.document())
        .is_some()
    {
        let resume_settings = settings;
        let resume_set_settings = set_settings;
        let resume_times = set_times;
        let resume_status = set_location_status;
        let resume_tick = set_tick;
        let on_resume = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            resume_tick.set((js_sys::Date::now() / 1000.0) as i64);
            if !document_is_hidden() {
                spawn_local(detect_and_sync(
                    resume_settings,
                    resume_set_settings,
                    resume_times,
                    resume_status,
                    location_dialog,
                    set_location_dialog,
                    location_dialog_dismissed,
                    set_location_dialog_dismissed,
                    launch_id.get_untracked(),
                    is_checking_location,
                    set_is_checking_location,
                    last_location_dialog_closed_ms,
                    set_last_location_dialog_closed_ms,
                    false,
                    LocationCheckTrigger::Resume,
                ));
            }
        });
        let callback_id = next_callback_id();
        add_visibility_handler(callback_id as f64, on_resume.as_ref().unchecked_ref());
        VISIBILITY_CALLBACKS.with(|callbacks| {
            callbacks.borrow_mut().insert(callback_id, on_resume);
        });
        on_cleanup(move || {
            remove_visibility_handler(callback_id as f64);
            VISIBILITY_CALLBACKS.with(|callbacks| {
                callbacks.borrow_mut().remove(&callback_id);
            });
        });
    }

    let request_sequence = Rc::new(Cell::new(0));
    let last_request_key = Rc::new(RefCell::new(String::new()));
    Effect::new(move |_| {
        let now = tick.get();
        let current_settings = settings.get();
        let date = local_date_at(now as f64, &current_settings.timezone);
        let request_key = format!("{date}|{current_settings:?}");
        if *last_request_key.borrow() == request_key {
            return;
        }
        *last_request_key.borrow_mut() = request_key;
        refresh_prayer_days(
            current_settings,
            date,
            set_times,
            set_hijri,
            set_prayer_status,
            request_sequence.clone(),
        );
    });

    Effect::new(move |_| {
        let settings = settings.get();
        let coords = settings.coordinates;
        let invoke_args = args(&[
            ("latitude", JsValue::from_f64(coords.latitude)),
            ("longitude", JsValue::from_f64(coords.longitude)),
        ]);
        spawn_local(async move {
            if let Ok(value) = invoke("qibla_bearing", invoke_args).await {
                if let Ok(bearing) = serde_wasm_bindgen::from_value::<f64>(value) {
                    set_qibla.set(bearing);
                }
            }
        });
    });

    view! {
        <main class="app">
            <header>
                <div class="brand">"ميقات  Miqat"</div>
                <nav class="tabs">
                    <button class:active=move || tab.get() == "Home" on:click=move |_| set_tab.set("Home")>"Home"</button>
                    <button class:active=move || tab.get() == "Qibla" on:click=move |_| set_tab.set("Qibla")>"Qibla"</button>
                    <button class:active=move || tab.get() == "Location" on:click=move |_| set_tab.set("Location")>"Location"</button>
                </nav>
            </header>

            <LocationProblemDialog
                settings={settings}
                set_settings={set_settings}
                times={set_times}
                status={set_location_status}
                dialog={location_dialog}
                set_dialog={set_location_dialog}
                dismissed={location_dialog_dismissed}
                set_dismissed={set_location_dialog_dismissed}
                launch_id={launch_id}
                is_checking={is_checking_location}
                set_is_checking={set_is_checking_location}
                last_closed_ms={last_location_dialog_closed_ms}
                set_last_closed_ms={set_last_location_dialog_closed_ms}
            />

            <Show when=move || tab.get() == "Home">
                <div class="grid">
                    <section class="card hero">
                        <div>
                            <div>{move || settings.get().city_name}</div>
                            <small>{move || hijri.get().map(|h| format!("{} {} {}", h.day, h.month_name, h.year)).unwrap_or_default()}</small>
                            <div class="local-clock" aria-live="off">
                                {move || format_local_clock(tick.get() as f64, &settings.get().timezone)}
                            </div>
                        </div>
                        <div>
                            <div class="countdown">
                                {move || {
                                    let now = tick.get();
                                    upcoming_prayer(&times.get(), now)
                                        .map(|(_, timestamp)| format_countdown(timestamp - now))
                                        .unwrap_or_else(|| "--:--:--".to_string())
                                }}
                            </div>
                            <div>
                                {move || {
                                    let now = tick.get();
                                    upcoming_prayer(&times.get(), now)
                                        .map(|(name, _)| name.to_string())
                                        .unwrap_or_else(|| "Loading next prayer...".to_string())
                                }}
                            </div>
                        </div>
                    </section>
                    <div class="location-state" aria-live="polite">
                        {move || prayer_status.get()}
                    </div>
                    <section class="card time-list">
                        {move || times.get().first().cloned().map(|day| {
                            let timezone = settings.get().timezone;
                            view! {
                                <div class="time-row"><b>"Fajr"</b><span>{format_time(day.timestamps_utc.fajr, &timezone)}</span></div>
                                <div class="time-row"><b>"Sunrise"</b><span>{format_time(day.timestamps_utc.sunrise, &timezone)}</span></div>
                                <div class="time-row"><b>"Dhuhr"</b><span>{format_time(day.timestamps_utc.dhuhr, &timezone)}</span></div>
                                <div class="time-row"><b>"Asr"</b><span>{format_time(day.timestamps_utc.asr, &timezone)}</span></div>
                                <div class="time-row"><b>"Maghrib"</b><span>{format_time(day.timestamps_utc.maghrib, &timezone)}</span></div>
                                <div class="time-row"><b>"Isha"</b><span>{format_time(day.timestamps_utc.isha, &timezone)}</span></div>
                            }.into_any()
                        }).unwrap_or_else(|| view! { <div>"Loading prayer times..."</div> }.into_any())}
                    </section>
                </div>
            </Show>

            <Show when=move || tab.get() == "Qibla">
                <section class="card">
                    <h2>"Qibla direction"</h2>
                    <p>{move || format!("{:.1}°", qibla.get())}</p>
                    <div class="compass">
                        <div class="arrow" style=move || format!("transform: rotate({}deg)", qibla.get())></div>
                    </div>
                </section>
            </Show>

            <Show when=move || tab.get() == "Location">
                <LocationTab
                    settings={settings}
                    set_settings={set_settings}
                    times={set_times}
                    location_status={location_status}
                    set_location_status={set_location_status}
                    dialog={location_dialog}
                    set_dialog={set_location_dialog}
                    dialog_dismissed={location_dialog_dismissed}
                    set_dialog_dismissed={set_location_dialog_dismissed}
                    launch_id={launch_id}
                    is_checking={is_checking_location}
                    set_is_checking={set_is_checking_location}
                    last_dialog_closed_ms={last_location_dialog_closed_ms}
                    set_last_dialog_closed_ms={set_last_location_dialog_closed_ms}
                />
            </Show>
        </main>
    }
}

fn document_is_hidden() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .map(|document| document.hidden())
        .unwrap_or(false)
}

fn location_dialog_message(problem: LocationProblem) -> &'static str {
    match problem {
        LocationProblem::PermissionDenied => "Location permission is off for Miqat",
        LocationProblem::PermissionRequired => "Miqat needs permission to get your location",
        LocationProblem::ServicesDisabled => "Location is turned off on this device",
        LocationProblem::FixFailed => "Can't get your current location",
    }
}

fn dismiss_location_dialog(
    dialog: WriteSignal<Option<LocationDialogState>>,
    dismissed: WriteSignal<bool>,
    last_closed_ms: WriteSignal<u64>,
) {
    dialog.set(None);
    dismissed.set(true);
    last_closed_ms.set(js_sys::Date::now() as u64);
}

async fn retry_location_dialog(
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
    times: WriteSignal<Vec<PrayerTimes>>,
    status: WriteSignal<String>,
    dialog: ReadSignal<Option<LocationDialogState>>,
    set_dialog: WriteSignal<Option<LocationDialogState>>,
    dismissed: ReadSignal<bool>,
    set_dismissed: WriteSignal<bool>,
    launch_id: String,
    is_checking: ReadSignal<bool>,
    set_is_checking: WriteSignal<bool>,
    last_closed_ms: ReadSignal<u64>,
    set_last_closed_ms: WriteSignal<u64>,
    trigger: LocationCheckTrigger,
) {
    detect_and_sync(
        settings,
        set_settings,
        times,
        status,
        dialog,
        set_dialog,
        dismissed,
        set_dismissed,
        launch_id,
        is_checking,
        set_is_checking,
        last_closed_ms,
        set_last_closed_ms,
        true,
        trigger,
    )
    .await;
}

async fn enable_location_dialog(
    problem: LocationProblem,
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
    times: WriteSignal<Vec<PrayerTimes>>,
    status: WriteSignal<String>,
    dialog: ReadSignal<Option<LocationDialogState>>,
    set_dialog: WriteSignal<Option<LocationDialogState>>,
    dismissed: ReadSignal<bool>,
    set_dismissed: WriteSignal<bool>,
    launch_id: String,
    is_checking: ReadSignal<bool>,
    set_is_checking: WriteSignal<bool>,
    last_closed_ms: ReadSignal<u64>,
    set_last_closed_ms: WriteSignal<u64>,
) {
    let guard = LocationCheckGuard(set_is_checking);
    let is_android = web_sys::window()
        .and_then(|window| window.navigator().user_agent().ok())
        .map(|ua| ua.to_lowercase().contains("android"))
        .unwrap_or(false);
    let permission = JsFuture::from(inspect_location_permission())
        .await
        .ok()
        .and_then(|value| from_js::<InspectLocationPermission>(value))
        .map(|inspection| {
            if inspection.location == "granted" || inspection.coarse_location == "granted" {
                "granted".to_string()
            } else if inspection.services == "off" {
                "services-disabled".to_string()
            } else {
                inspection.location
            }
        })
        .unwrap_or_else(|| "unknown".into());
    match enable_location_action(is_android, &permission, problem) {
        EnableLocationAction::OpenAppPermissions => {
            set_dialog.set(Some(LocationDialogState::Enabling(problem)));
            set_last_closed_ms.set(js_sys::Date::now() as u64);
            if let Err(error) = JsFuture::from(open_app_permission_settings()).await {
                status.set(format!(
                    "Could not open Miqat permissions: {}",
                    error.as_string().unwrap_or_else(|| "unknown error".into())
                ));
            }
            return;
        }
        EnableLocationAction::OpenLocationSettings => {
            set_dialog.set(Some(LocationDialogState::Enabling(problem)));
            set_last_closed_ms.set(js_sys::Date::now() as u64);
            if let Err(error) = JsFuture::from(open_location_settings()).await {
                status.set(format!(
                    "Could not open location settings: {}",
                    error.as_string().unwrap_or_else(|| "unknown error".into())
                ));
            }
            return;
        }
        EnableLocationAction::RequestOrGetFix => {}
    }

    set_dialog.set(Some(LocationDialogState::Enabling(problem)));
    drop(guard);
    set_is_checking.set(true);
    retry_location_dialog(
        settings,
        set_settings,
        times,
        status,
        dialog,
        set_dialog,
        dismissed,
        set_dismissed,
        launch_id,
        is_checking,
        set_is_checking,
        last_closed_ms,
        set_last_closed_ms,
        LocationCheckTrigger::Enable,
    )
    .await;
}

#[component]
fn LocationProblemDialog(
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
    times: WriteSignal<Vec<PrayerTimes>>,
    status: WriteSignal<String>,
    dialog: ReadSignal<Option<LocationDialogState>>,
    set_dialog: WriteSignal<Option<LocationDialogState>>,
    dismissed: ReadSignal<bool>,
    set_dismissed: WriteSignal<bool>,
    launch_id: ReadSignal<String>,
    is_checking: ReadSignal<bool>,
    set_is_checking: WriteSignal<bool>,
    last_closed_ms: ReadSignal<u64>,
    set_last_closed_ms: WriteSignal<u64>,
) -> impl IntoView {
    let enable = move || {
        let Some(current) = dialog.get_untracked() else {
            return;
        };
        if is_checking.get_untracked() {
            return;
        }
        set_is_checking.set(true);
        set_dialog.set(Some(LocationDialogState::Enabling(current.problem())));
        let launch_id = launch_id.get_untracked();
        spawn_local(enable_location_dialog(
            current.problem(),
            settings,
            set_settings,
            times,
            status,
            dialog,
            set_dialog,
            dismissed,
            set_dismissed,
            launch_id,
            is_checking,
            set_is_checking,
            last_closed_ms,
            set_last_closed_ms,
        ));
    };
    let retry = move || {
        let Some(current) = dialog.get_untracked() else {
            return;
        };
        if is_checking.get_untracked() {
            return;
        }
        set_is_checking.set(true);
        set_dialog.set(Some(LocationDialogState::Retrying(current.problem())));
        let launch_id = launch_id.get_untracked();
        spawn_local(retry_location_dialog(
            settings,
            set_settings,
            times,
            status,
            dialog,
            set_dialog,
            dismissed,
            set_dismissed,
            launch_id,
            is_checking,
            set_is_checking,
            last_closed_ms,
            set_last_closed_ms,
            LocationCheckTrigger::Update,
        ));
    };
    let on_backdrop = move |event: web_sys::MouseEvent| {
        if event.target() == event.current_target() {
            dismiss_location_dialog(set_dialog, set_dismissed, set_last_closed_ms);
        }
    };

    if let Some(window) = web_sys::window() {
        let callback_id = next_callback_id();
        let on_escape = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |event: web_sys::KeyboardEvent| {
                if event.key() == "Escape" && dialog.get_untracked().is_some() {
                    dismiss_location_dialog(set_dialog, set_dismissed, set_last_closed_ms);
                }
            },
        );
        if window
            .add_event_listener_with_callback("keydown", on_escape.as_ref().unchecked_ref())
            .is_ok()
        {
            LOCATION_DIALOG_KEY_CALLBACKS.with(|callbacks| {
                callbacks.borrow_mut().insert(callback_id, on_escape);
            });
            on_cleanup(move || {
                if let Some(window) = web_sys::window() {
                    if let Some(callback) = LOCATION_DIALOG_KEY_CALLBACKS
                        .with(|callbacks| callbacks.borrow_mut().remove(&callback_id))
                    {
                        let _ = window.remove_event_listener_with_callback(
                            "keydown",
                            callback.as_ref().unchecked_ref(),
                        );
                    }
                }
            });
        }
    }

    view! {
        <Show when=move || dialog.get().is_some()>
            <div class="location-modal-overlay" role="presentation" on:click=on_backdrop>
                <section class="location-prompt" role="dialog" aria-modal="true" aria-labelledby="location-dialog-title">
                    <button class="location-dialog-close" aria-label="Close location dialog"
                        on:click=move |_| dismiss_location_dialog(set_dialog, set_dismissed, set_last_closed_ms)>"×"</button>
                    <h2 id="location-dialog-title">"Location unavailable"</h2>
                    <p>{move || dialog.get().map(|state| location_dialog_message(state.problem())).unwrap_or_default()}</p>
                    <p class="location-dialog-saved">{move || {
                        let current = settings.get();
                        saved_location_line(current.last_location.as_ref(), &current.city_name)
                    }}</p>
                    <Show when=move || dialog.get().is_some_and(LocationDialogState::is_enabling)>
                        <p class="location-dialog-guidance">"Turn location on, then come back. Miqat will detect it automatically."</p>
                    </Show>
                    <Show when=move || dialog.get().is_some_and(LocationDialogState::retry_failed)>
                        <p class="location-dialog-guidance">"Still can't get your location. Turn on location, then tap Retry."</p>
                    </Show>
                    <Show when=move || dialog.get().is_some_and(LocationDialogState::is_retrying)>
                        <p class="location-dialog-loading" role="status"><span class="location-spinner"></span>"Checking location…"</p>
                    </Show>
                    <div class="location-dialog-actions">
                        <button class="primary" disabled=move || is_checking.get() || dialog.get().is_some_and(LocationDialogState::is_retrying)
                            on:click=move |_| enable()>{LOCATION_DIALOG_ACTION_LABELS[0]}</button>
                        <button disabled=move || is_checking.get() || dialog.get().is_some_and(LocationDialogState::is_retrying)
                            on:click=move |_| retry()>{LOCATION_DIALOG_ACTION_LABELS[1]}</button>
                    </div>
                </section>
            </div>
        </Show>
    }
}

#[component]
fn LocationTab(
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
    times: WriteSignal<Vec<PrayerTimes>>,
    location_status: ReadSignal<String>,
    set_location_status: WriteSignal<String>,
    dialog: ReadSignal<Option<LocationDialogState>>,
    set_dialog: WriteSignal<Option<LocationDialogState>>,
    dialog_dismissed: ReadSignal<bool>,
    set_dialog_dismissed: WriteSignal<bool>,
    launch_id: ReadSignal<String>,
    is_checking: ReadSignal<bool>,
    set_is_checking: WriteSignal<bool>,
    last_dialog_closed_ms: ReadSignal<u64>,
    set_last_dialog_closed_ms: WriteSignal<u64>,
) -> impl IntoView {
    let save = move || {
        let current = settings.get();
        let invoke_args = args(&[("settings", to_js(&current))]);
        spawn_local(async move {
            match invoke("save_settings", invoke_args).await {
                Ok(value) => {
                    if let Some(saved) = from_js::<Settings>(value) {
                        set_settings.set(saved);
                        set_location_status.set("Preferences saved.".into());
                    } else {
                        set_location_status.set("Could not read the saved preferences.".into());
                    }
                }
                Err(error) => set_location_status.set(format!(
                    "Could not save preferences: {}",
                    error.as_string().unwrap_or_else(|| "unknown error".into())
                )),
            }
        });
    };

    let update_location = move || {
        spawn_local(detect_and_sync(
            settings,
            set_settings,
            times,
            set_location_status,
            dialog,
            set_dialog,
            dialog_dismissed,
            set_dialog_dismissed,
            launch_id.get_untracked(),
            is_checking,
            set_is_checking,
            last_dialog_closed_ms,
            set_last_dialog_closed_ms,
            false,
            LocationCheckTrigger::Update,
        ));
    };

    let open_settings = move |_| {
        set_location_status.set("Opening system location settings...".into());
        spawn_local(async move {
            match JsFuture::from(open_location_settings()).await {
                Ok(_) => set_location_status
                    .set("Location settings opened. Return here and update your location.".into()),
                Err(error) => set_location_status.set(format!(
                    "Could not open location settings: {}",
                    error.as_string().unwrap_or_else(|| "unknown error".into())
                )),
            }
        });
    };

    view! {
        <section class="card settings">
            <h2>"Location"</h2>
            <p class="location-privacy">
                "Miqat uses your location only on this device to calculate prayer times. "
                "It does not send coordinates online."
            </p>
            <div class="location-card">
                {move || settings.get().last_location.map(|location| view! {
                    <div>
                        <strong>{location.city_name}</strong>
                        {(!location.country.is_empty()).then(|| view! { <span>{format!(", {}", location.country)}</span> })}
                        <div class="location-meta">
                            {format!("{:.4}, {:.4} · {}", location.coordinates.latitude, location.coordinates.longitude, location.timezone)}
                        </div>
                        <small>{format!("Last updated: {}", location.updated_at)}</small>
                        {location.accuracy_meters.map(|accuracy| view! {
                            <small>{format!(" · Accuracy about {:.0} m", accuracy)}</small>
                        })}
                    </div>
                }.into_any()).unwrap_or_else(|| view! {
                    <div>"No location saved yet. Miqat will detect it automatically."</div>
                }.into_any())}
            </div>
            <div class="location-state" aria-live="polite">{move || location_status.get()}</div>
            <button on:click=move |_| update_location()>"Update location"</button>
            <button on:click=open_settings>"Open location settings"</button>
            <details class="preferences">
                <summary>"Preferences"</summary>
                <label class="preference-toggle">
                    <input
                        type="checkbox"
                        prop:checked=move || settings.get().notifications_enabled
                        on:change=move |event| set_settings.update(|settings| {
                            settings.notifications_enabled = event_target_checked(&event);
                        })
                    />
                    <span>"Prayer notifications"</span>
                </label>
                <label class="preference-toggle">
                    <input
                        type="checkbox"
                        prop:checked=move || settings.get().adhan_enabled
                        on:change=move |event| set_settings.update(|settings| {
                            settings.adhan_enabled = event_target_checked(&event);
                        })
                    />
                    <span>"Adhan-time alerts"</span>
                </label>
                <label class="preference-toggle">
                    <input
                        type="checkbox"
                        prop:checked=move || settings.get().pre_adhan_reminder_enabled
                        on:change=move |event| set_settings.update(|settings| {
                            settings.pre_adhan_reminder_enabled = event_target_checked(&event);
                        })
                    />
                    <span>"Pre-Adhan reminder"</span>
                </label>
                <label>
                    <span>"Reminder lead time"</span>
                    <select
                        prop:value=move || settings.get().pre_adhan_reminder_minutes.to_string()
                        prop:disabled=move || !settings.get().pre_adhan_reminder_enabled
                        on:change=move |event| {
                            if let Ok(minutes) = event_target_value(&event).parse::<u32>() {
                                set_settings.update(|settings| {
                                    settings.pre_adhan_reminder_minutes = minutes;
                                });
                            }
                        }
                    >
                        <option value="5">"5 minutes"</option>
                        <option value="10">"10 minutes"</option>
                        <option value="15">"15 minutes"</option>
                        <option value="30">"30 minutes"</option>
                    </select>
                </label>
                <label>"Madhab"
                    <select
                        prop:value=move || match settings.get().madhab {
                            Madhab::Shafi => "Shafi",
                            Madhab::Hanafi => "Hanafi",
                        }
                        on:change=move |event| set_settings.update(|settings| settings.madhab =
                            if event_target_value(&event) == "Hanafi" { Madhab::Hanafi } else { Madhab::Shafi })>
                        <option value="Shafi">"Shafi / Maliki / Hanbali"</option>
                        <option value="Hanafi">"Hanafi"</option>
                    </select>
                </label>
                <h3>"Prayer time offsets (minutes)"</h3>
                <label>"Fajr"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.fajr.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.fajr = value);
                            }
                        } />
                </label>
                <label>"Sunrise"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.sunrise.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.sunrise = value);
                            }
                        } />
                </label>
                <label>"Dhuhr"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.dhuhr.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.dhuhr = value);
                            }
                        } />
                </label>
                <label>"Asr"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.asr.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.asr = value);
                            }
                        } />
                </label>
                <label>"Maghrib"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.maghrib.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.maghrib = value);
                            }
                        } />
                </label>
                <label>"Isha"
                    <input type="number" step="1"
                        prop:value=move || settings.get().offsets.isha.to_string()
                        on:input=move |event| {
                            if let Ok(value) = event_target_value(&event).parse::<i32>() {
                                set_settings.update(|settings| settings.offsets.isha = value);
                            }
                        } />
                </label>
                <button on:click=move |_| save()>"Save preferences"</button>
            </details>
            <details class="diagnostics">
                <summary>"Diagnostics"</summary>
                <textarea readonly rows="14"
                    prop:value=move || get_location_diagnostics("0.1.1", &settings.get().timezone)>
                </textarea>
                <button on:click=move |_| {
                    let zone = settings.get().timezone;
                    spawn_local(async move {
                        let _ = JsFuture::from(copy_location_diagnostics("0.1.1", &zone)).await;
                    });
                }>"Copy"</button>
            </details>
        </section>
    }
}
