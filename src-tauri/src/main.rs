// Windows 下不创建控制台窗口；调试版同样生效，日志统一写入 UserFiles/logs。
#![windows_subsystem = "windows"]

fn main() {
    weixin_multi_account_lib::run()
}
