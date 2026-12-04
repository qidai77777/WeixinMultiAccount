//! 真机诊断（只在 `cargo test` 里跑，`#[ignore]` 手动触发）：
//! ```bash
//! cargo test probe_real -- --ignored --nocapture
//! ```
//! 输出：路径探测结果 → 微信进程 → 每个进程的顶层窗口（类名/标题/矩形）→
//! 登录/主窗规则命中 → 账号列表 → 各模式补丁适配状态。

use crate::account;
use crate::config::Config;
use crate::patch::cache::{self, ScanCtx};
use crate::patch::service::{self, PatchCtx};
use crate::weixin;
use crate::win::{proc, window};

#[test]
#[ignore]
fn probe_real() {
    let config = Config::new();
    let cfg = config.sw_config();
    println!("\n=== 1. 路径探测 ===");
    let d = weixin::detect(&cfg);
    println!("inst_path : {} ({})", d.inst_path, d.sources.get("inst_path").cloned().unwrap_or_default());
    println!("data_dir  : {} ({})", d.data_dir, d.sources.get("data_dir").cloned().unwrap_or_default());
    println!("dll_dir   : {} ({})", d.dll_dir, d.sources.get("dll_dir").cloned().unwrap_or_default());
    println!("version   : {} → {}", d.version, d.short_version);
    for c in &d.checks {
        println!("check {:10} {} {} {}", c.kind, c.ok, c.level, c.message);
    }

    println!("\n=== 2. 进程 ===");
    let wildcards = weixin::list(&["executable_wildcards"]);
    let raw = proc::pids_by_wildcards(&wildcards);
    println!("raw pids ({}): {:?}", raw.len(), raw);
    let pids = account::weixin_pids(&cfg);
    println!("filtered pids ({}): {:?}", pids.len(), pids);
    for &pid in &pids {
        println!("  pid {:>6} {}", pid, proc::image_path(pid).unwrap_or_default());
    }

    println!("\n=== 3. 顶层窗口 ===");
    for &pid in &pids {
        for h in window::windows_of_pid(pid) {
            let (x, y, w, hh) = window::rect(h);
            println!(
                "  pid {:>6} hwnd 0x{:x} vis={} class={:<28} rect={},{} {}x{} title={}",
                pid,
                h,
                window::is_visible(h),
                window::class_name(h),
                x,
                y,
                w,
                hh,
                window::title(h)
            );
        }
    }

    println!("\n=== 4. 规则命中 ===");
    let ver = d.short_version.clone();
    for wnd in ["login", "main"] {
        let rules = weixin::wnd_rules(wnd, &ver);
        println!("{wnd} rules: {}", serde_json::to_string(&rules).unwrap_or_default());
        for &pid in &pids {
            let hits = window::find_by_rules(pid, &rules);
            if !hits.is_empty() {
                println!("  {wnd} pid {pid} → {:?}", hits);
            }
        }
    }

    println!("\n=== 5. 账号 ===");
    let accs = account::account_views(&cfg, &config.acc_map(), &std::sync::Arc::new(std::sync::Mutex::new(Default::default())));
    for a in &accs {
        println!(
            "  [{}] id={} invalid={} channel={}",
            a.display_name, a.id, a.invalid, a.channel
        );
    }

    println!("\n=== 6. 补丁扫描 ===");
    let mut cache_value = config.cache();
    let mut ctx = ScanCtx::new(&cfg.inst_path, &cfg.data_dir, &cfg.dll_dir, &ver);
    for mode in ["anti-revoke", "coexist"] {
        let r = cache::build_mode(&mut cache_value, mode, &mut ctx);
        println!("{mode}: {:?}", r);
        let pctx = PatchCtx {
            cfg: &cfg,
            version: ver.clone(),
        };
        for ch in service::channel_ids(mode) {
            let st = service::status(&cache_value, mode, &ch, &pctx, None);
            let entries = cache::precise_entries(&cache_value, mode, &ch, &ver);
            println!(
                "   {:<14} status={:?} entries={} patches={}",
                ch,
                st,
                entries.len(),
                entries
                    .iter()
                    .map(|e| e.get("patches").and_then(|p| p.as_array()).map(|a| a.len()).unwrap_or(0))
                    .sum::<usize>()
            );
        }
    }
}
