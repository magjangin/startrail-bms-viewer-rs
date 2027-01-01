#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// `cargo build --release`는 화면 파일을 넣지 않아, 켜면 "localhost 연결을 거부했습니다"만 나온다.
// 2026-12-31에 그렇게 만든 실행 파일이 배포 폴더에 들어간 적이 있어 컴파일 단계에서 막는다.
#[cfg(not(any(debug_assertions, test)))]
const _: () = assert!(
    !tauri::is_dev(),
    "화면이 빠진 실행 파일이 됩니다. `npx tauri build --no-bundle`로 만드세요."
);

fn main() {
    startrail_bms_viewer_rs_lib::run()
}
