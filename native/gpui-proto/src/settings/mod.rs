//! SettingsDialog.tsx, rendered as a GPUI overlay over the current workspace.
mod agents;
pub(crate) use agents::default_model;
mod accent;
mod appearance;
mod appearance_write;
pub(crate) mod backgrounds;
mod browser;
mod colors;
mod computers;
mod controls;
mod data;
mod mobile;
pub(crate) mod motion;
mod plugins;
mod provider;
pub(crate) mod quick;
mod terminal;
pub(crate) mod terminal_icons;
pub(crate) mod theme;
mod theme_pack;
mod tools;
pub(crate) mod typography;
mod usage;
pub(crate) mod widgets;
pub(crate) mod worktrees;

use crate::{
    icon,
    machines::Computers,
    palette::Palette,
    shell::Shell,
    store::{Store, StoreEvent, operation_id},
};
use gpui_kit::{
    base::Scrollbar,
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use threadterm_mac as mac;
use widgets::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SettingFieldDef {
    tab: &'static str,
    target: &'static str,
    agent: Option<&'static str>,
    cn: &'static str,
    en: &'static str,
    description_cn: &'static str,
    description_en: &'static str,
    aliases: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettingField {
    tab: &'static str,
    target: String,
    agent: Option<String>,
    cn: String,
    en: String,
    description_cn: String,
    description_en: String,
    aliases: String,
}

impl From<SettingFieldDef> for SettingField {
    fn from(field: SettingFieldDef) -> Self {
        Self {
            tab: field.tab,
            target: field.target.into(),
            agent: field.agent.map(str::to_owned),
            cn: field.cn.into(),
            en: field.en.into(),
            description_cn: field.description_cn.into(),
            description_en: field.description_en.into(),
            aliases: field.aliases.into(),
        }
    }
}

const fn indexed_field(
    tab: &'static str,
    target: &'static str,
    cn: &'static str,
    en: &'static str,
    aliases: &'static str,
) -> SettingFieldDef {
    SettingFieldDef { tab, target, agent: None, cn, en, description_cn: "", description_en: "", aliases }
}

// User-visible settings fields. Action-only controls point at the card that
// explains their effect. Provider status/default/advanced fields are derived
// from provider.list by matching_fields, so plugin agents are searchable too.
const FIELDS: &[SettingFieldDef] = &[
    SettingFieldDef {
        tab: "appearance", target: "typography-ui-font", agent: None,
        cn: "界面字体", en: "Interface font",
        description_cn: "选择本机界面字体", description_en: "Choose an installed interface font",
        aliases: "字体 font UI Segoe",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-ui-size", agent: None,
        cn: "界面字号", en: "Interface size",
        description_cn: "缩放界面文字、间距和图标", description_en: "Scale interface text, spacing, and icons",
        aliases: "字体大小 字号 放大 缩小 zoom font size UI",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-chat-size", agent: None,
        cn: "聊天正文字号", en: "Chat text size",
        description_cn: "调整聊天正文的大小", description_en: "Change the size of chat messages",
        aliases: "聊天 字号 字体大小 chat font size",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-composer-follow", agent: None,
        cn: "输入框跟随正文", en: "Composer follows chat",
        description_cn: "为输入框沿用聊天正文设置", description_en: "Use chat typography in the composer",
        aliases: "输入框 跟随 composer follow chat",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-composer-font", agent: None,
        cn: "输入框字体", en: "Composer font",
        description_cn: "为输入框选择字体", description_en: "Choose a font for the composer",
        aliases: "输入框 字体 composer font",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-composer-size", agent: None,
        cn: "输入框字号", en: "Composer size",
        description_cn: "单独调整输入框文字大小", description_en: "Change the composer text size",
        aliases: "输入框 字号 字体大小 composer font size",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-code-font", agent: None,
        cn: "代码字体", en: "Code font",
        description_cn: "选择编辑器和代码块的等宽字体", description_en: "Choose a monospace font for the editor and code blocks",
        aliases: "代码字体 编辑器 等宽 code monospace",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-code-size", agent: None,
        cn: "代码字号", en: "Code size",
        description_cn: "调整编辑器、差异和代码块", description_en: "Change text size in the editor, diffs, and code blocks",
        aliases: "代码 字号 code font size diff",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-terminal-follow", agent: None,
        cn: "终端跟随代码", en: "Terminal follows code",
        description_cn: "在终端使用代码字体和字号", description_en: "Use the code font and size in the terminal",
        aliases: "终端 跟随 terminal follow code",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-terminal-font", agent: None,
        cn: "终端字体", en: "Terminal font",
        description_cn: "选择终端使用的等宽字体", description_en: "Choose a monospace terminal font",
        aliases: "终端 字体 terminal font",
    },
    SettingFieldDef {
        tab: "appearance", target: "typography-terminal-size", agent: None,
        cn: "终端字号", en: "Terminal size",
        description_cn: "调整终端网格的文字大小", description_en: "Change the text size of the terminal grid",
        aliases: "终端字太小 终端 字号 terminal font size",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-appearance-mode",
        agent: None,
        cn: "外观模式",
        en: "Appearance mode",
        description_cn: "跟随系统，或使用浅色、深色外观",
        description_en: "Follow the system or use light or dark appearance",
        aliases: "外观 appearance 自动 auto 浅色 light 深色 dark",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-language",
        agent: None,
        cn: "显示语言",
        en: "Display language",
        description_cn: "切换所有窗口的界面语言",
        description_en: "Change the interface language across all windows",
        aliases: "语言 language 中文 english",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-theme",
        agent: None,
        cn: "主题",
        en: "Theme",
        description_cn: "选择界面主题",
        description_en: "Choose an interface theme",
        aliases: "外观 theme 配色 preset 浏览 browse",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-accent",
        agent: None,
        cn: "强调色",
        en: "Accent colour",
        description_cn: "随主题或选一个强调色",
        description_en: "Use the theme accent or choose a colour",
        aliases: "颜色 accent color 随主题",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-theme-colors",
        agent: None,
        cn: "编辑主题颜色",
        en: "Edit theme colours",
        description_cn: "调整颜色及恢复基准边框",
        description_en: "Edit colours or restore the base border",
        aliases: "颜色 color hex palette 边框 border",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-theme-packs",
        agent: None,
        cn: "主题包",
        en: "Theme packs",
        description_cn: "导入或导出主题和图片",
        description_en: "Import or export themes and pictures",
        aliases: "主题包 导入 导出 theme pack import export",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-background-picture",
        agent: None,
        cn: "背景图片",
        en: "Background picture",
        description_cn: "选择背景图片，调整适配、焦点、透明度、遮罩、模糊和缩放",
        description_en: "Choose a picture and adjust fit, focus, opacity, overlay, blur and scale",
        aliases: "图片 背景 picture wallpaper opacity overlay blur scale",
    },
    SettingFieldDef {
        tab: "appearance",
        target: "settings-motion",
        agent: None,
        cn: "动效",
        en: "Motion",
        description_cn: "跟随系统、正常、减少或关闭动画",
        description_en: "Follow the system, reduce or turn off animations",
        aliases: "动画 减少动画 animation reduced motion",
    },
    SettingFieldDef {
        tab: "controls",
        target: "showMainWindow",
        agent: None,
        cn: "命令面板快捷键",
        en: "Command palette shortcut",
        description_cn: "打开命令面板的全局组合键",
        description_en: "Global shortcut that opens the command palette",
        aliases: "快捷键 input hotkey 全局 global ctrl k",
    },
    SettingFieldDef {
        tab: "controls",
        target: "floatLastSession",
        agent: None,
        cn: "浮窗快捷键",
        en: "Floating window shortcut",
        description_cn: "打开最近会话浮窗的全局组合键",
        description_en: "Global shortcut that opens the latest session in a floating window",
        aliases: "快捷键 input hotkey 浮窗 floating window",
    },
    SettingFieldDef {
        tab: "controls",
        target: "quick-add",
        agent: None,
        cn: "常用消息",
        en: "Quick messages",
        description_cn: "添加、编辑或排序编写器中的常用内容",
        description_en: "Add, edit or reorder reusable composer messages",
        aliases: "常用消息 快捷消息 quick messages snippets 输入",
    },
    SettingFieldDef {
        tab: "background",
        target: "native",
        agent: None,
        cn: "系统通知",
        en: "System notifications",
        description_cn: "ThreadTerm 在后台时显示系统通知",
        description_en: "Show system notifications while ThreadTerm is in the background",
        aliases: "通知 notification toast 系统 native",
    },
    SettingFieldDef {
        tab: "background",
        target: "attention",
        agent: None,
        cn: "待回答和出错的通知",
        en: "Needs-attention notifications",
        description_cn: "待回答或出错时通知",
        description_en: "Notify for approvals, waiting or failures",
        aliases: "待处理 批准 approval waiting failure attention",
    },
    SettingFieldDef {
        tab: "background",
        target: "completed",
        agent: None,
        cn: "完成通知",
        en: "Completion notifications",
        description_cn: "回复完成或终端结束时通知",
        description_en: "Notify when replies finish or terminals end",
        aliases: "完成 回复 reply terminal ended completed",
    },
    SettingFieldDef {
        tab: "background",
        target: "sound",
        agent: None,
        cn: "播放提示音",
        en: "Play a sound",
        description_cn: "收到后台通知时播放提示音",
        description_en: "Play a sound for background notifications",
        aliases: "提示音 sound notification",
    },
    SettingFieldDef {
        tab: "background",
        target: "login-start",
        agent: None,
        cn: "登录时启动",
        en: "Start at sign-in",
        description_cn: "登录 Windows 后自动启动 ThreadTerm",
        description_en: "Start ThreadTerm automatically after signing in to Windows",
        aliases: "启动 startup login launch 开机 自启动 登录",
    },
    SettingFieldDef {
        tab: "background",
        target: "start-in-tray",
        agent: None,
        cn: "启动到托盘",
        en: "Start in tray",
        description_cn: "登录启动时不打开主窗口",
        description_en: "Keep the main window hidden when starting at sign-in",
        aliases: "托盘 tray 启动 startup 后台 background",
    },
    SettingFieldDef {
        tab: "background",
        target: "close-to-tray",
        agent: None,
        cn: "关闭到托盘",
        en: "Close to tray",
        description_cn: "关闭主窗口后继续在托盘运行",
        description_en: "Keep ThreadTerm running in the tray after closing the main window",
        aliases: "托盘 tray 关闭 close 后台 background 退出 quit",
    },
    SettingFieldDef {
        tab: "background",
        target: "island",
        agent: None,
        cn: "任务岛",
        en: "Task island",
        description_cn: "在屏幕顶部显示后台任务",
        description_en: "Show background tasks at the top of the screen",
        aliases: "任务岛 task island 后台 running",
    },
    SettingFieldDef {
        tab: "background",
        target: "islandAlert",
        agent: None,
        cn: "任务岛提醒",
        en: "Task island alert",
        description_cn: "需要处理时展开任务岛",
        description_en: "Expand the task island when something needs attention",
        aliases: "任务岛 提醒 alert expand 待处理",
    },
    SettingFieldDef {
        tab: "background",
        target: "islandToasts",
        agent: None,
        cn: "任务岛系统通知",
        en: "Task island system notifications",
        description_cn: "任务岛显示时也弹出系统通知",
        description_en: "Also show system notifications while the task island is visible",
        aliases: "任务岛 toast notification 系统通知",
    },
    SettingFieldDef {
        tab: "background",
        target: "taskbarBadge",
        agent: None,
        cn: "任务栏状态",
        en: "Taskbar status",
        description_cn: "在任务栏图标显示进行中和待回答状态",
        description_en: "Show running and needs-attention state on the taskbar icon",
        aliases: "任务栏 taskbar badge",
    },
    SettingFieldDef {
        tab: "background",
        target: "lightweight",
        agent: None,
        cn: "轻量模式",
        en: "Lightweight mode",
        description_cn: "在主窗口打开会话，不使用独立浮窗",
        description_en: "Open sessions in the main window instead of separate floating windows",
        aliases: "轻量模式 后台 lightweight background 浮窗",
    },
    SettingFieldDef {
        tab: "terminal",
        target: "completion-hints",
        agent: None,
        cn: "AI 补全兼容性",
        en: "AI completion compatibility",
        description_cn: "启用终端补全输入兼容启发式",
        description_en: "Enable the terminal completion input compatibility heuristic",
        aliases: "补全 completion compatibility heuristic 兼容 控制 controls",
    },
    SettingFieldDef {
        tab: "terminal",
        target: "conpty-host",
        agent: None,
        cn: "终端控制台主机",
        en: "Terminal console host",
        description_cn: "选择随附的 OpenConsole 或系统控制台主机",
        description_en: "Choose the bundled OpenConsole or the system console host",
        aliases: "openconsole conpty 控制台 console host 控制 controls",
    },
    SettingFieldDef {
        tab: "agents",
        target: "grok-proxy-mode",
        agent: Some("grok"),
        cn: "网络与代理",
        en: "Network & proxy",
        description_cn: "为 Grok 选择环境变量或自定义代理",
        description_en: "Choose inherited environment variables or a custom proxy for Grok",
        aliases: "grok 代理 proxy 网络 network http https",
    },
    SettingFieldDef {
        tab: "agents",
        target: "grok-proxy-url",
        agent: Some("grok"),
        cn: "Grok 代理地址",
        en: "Grok proxy URL",
        description_cn: "设置新 Grok 会话使用的 HTTP 或 HTTPS 代理",
        description_en: "Set the HTTP or HTTPS proxy used by new Grok sessions",
        aliases: "grok 代理地址 proxy url http https",
    },
    SettingFieldDef {
        tab: "agents",
        target: "grok-no-proxy",
        agent: Some("grok"),
        cn: "Grok 绕过主机",
        en: "Grok bypass hosts",
        description_cn: "设置不经过代理的主机",
        description_en: "Set hosts that bypass the proxy",
        aliases: "grok no_proxy no proxy 绕过主机 bypass hosts",
    },
    SettingFieldDef {
        tab: "agents",
        target: "auth-method",
        agent: Some("antigravity"),
        cn: "登录方式与密钥",
        en: "Sign-in method & keys",
        description_cn: "选择 Antigravity 登录方式",
        description_en: "Choose how Antigravity signs in",
        aliases: "antigravity 登录 sign in auth oauth agent platform gemini api key 密钥",
    },
    SettingFieldDef {
        tab: "agents",
        target: "auth-project",
        agent: Some("antigravity"),
        cn: "Google Cloud 项目",
        en: "Google Cloud project",
        description_cn: "设置 Antigravity Agent Platform 项目",
        description_en: "Set the Antigravity Agent Platform project",
        aliases: "antigravity project 项目 google cloud vertex agent platform",
    },
    SettingFieldDef {
        tab: "agents",
        target: "auth-location",
        agent: Some("antigravity"),
        cn: "Google Cloud 位置",
        en: "Google Cloud location",
        description_cn: "设置 Antigravity Agent Platform 位置",
        description_en: "Set the Antigravity Agent Platform location",
        aliases: "antigravity location region 位置 区域 google cloud",
    },
    SettingFieldDef {
        tab: "agents",
        target: "auth-secret",
        agent: Some("antigravity"),
        cn: "Antigravity API 密钥",
        en: "Antigravity API key",
        description_cn: "保存或移除 Antigravity API 密钥",
        description_en: "Save or remove the Antigravity API key",
        aliases: "antigravity api key 密钥 gemini google",
    },
    SettingFieldDef {
        tab: "terminal",
        target: "default-shell",
        agent: None,
        cn: "默认 Shell",
        en: "Default shell",
        description_cn: "新建终端使用的 Shell",
        description_en: "Choose the shell used by new terminals",
        aliases: "终端 terminal shell",
    },
    SettingFieldDef {
        tab: "terminal",
        target: "terminal-icons",
        agent: None,
        cn: "终端图标",
        en: "Terminal icons",
        description_cn: "为终端程序添加、编辑或删除图标规则",
        description_en: "Add, edit or remove icon rules for terminal programs",
        aliases: "终端 图标 icons rule match 程序 executable",
    },
    SettingFieldDef {
        tab: "browser",
        target: "browser-eval",
        agent: None,
        cn: "浏览器页面代码",
        en: "Browser page code",
        description_cn: "允许智能体请求执行浏览器页面代码",
        description_en: "Allow agents to request browser page code execution",
        aliases: "浏览器 browser eval javascript 页面代码 执行",
    },
    SettingFieldDef {
        tab: "browser",
        target: "unload-minutes",
        agent: None,
        cn: "闲置页面卸载",
        en: "Unload inactive pages",
        description_cn: "设置隐藏页面保持加载的分钟数",
        description_en: "Set how many minutes hidden pages stay loaded",
        aliases: "浏览器 browser 闲置 inactive unload memory 分钟",
    },
    SettingFieldDef {
        tab: "browser",
        target: "link-target",
        agent: None,
        cn: "链接打开位置",
        en: "Open links in",
        description_cn: "选择内置浏览器或系统浏览器",
        description_en: "Choose the built-in browser or the system browser",
        aliases: "浏览器 browser 链接 links system builtin 默认",
    },
    SettingFieldDef {
        tab: "browser",
        target: "dev-server-offers",
        agent: None,
        cn: "开发服务器建议",
        en: "Development server suggestions",
        description_cn: "识别本机开发服务器地址时提供浏览器操作",
        description_en: "Offer browser actions for detected local development servers",
        aliases: "localhost 本机 开发服务器 dev server preview 预览",
    },
    SettingFieldDef {
        tab: "browser",
        target: "clear-browser-data",
        agent: None,
        cn: "清除浏览数据",
        en: "Clear browsing data",
        description_cn: "清除内置浏览器 Cookie、网站存储和缓存",
        description_en: "Clear cookies, site storage and cache from the built-in browser",
        aliases: "清除 clear cookie cache 缓存 网站存储 browser data",
    },
    SettingFieldDef {
        tab: "devices",
        target: "phone-enable",
        agent: None,
        cn: "设备与连接",
        en: "Devices & connections",
        description_cn: "启用电脑和手机的远程连接",
        description_en: "Enable remote connections for computers and phones",
        aliases: "电脑 computer 手机 phone network 设备 connection mobile access",
    },
    SettingFieldDef {
        tab: "devices",
        target: "phone-tailscale",
        agent: None,
        cn: "Tailscale 网络限制",
        en: "Tailscale network restriction",
        description_cn: "只接受 Tailscale 网络中的设备",
        description_en: "Accept only devices on the Tailscale network",
        aliases: "网络 network tailscale vpn 设备 connection",
    },
    SettingFieldDef {
        tab: "devices",
        target: "phone-permission",
        agent: None,
        cn: "新设备权限",
        en: "New device access",
        description_cn: "选择新配对设备的只读或完全控制权限",
        description_en: "Choose read-only or full-control access for newly paired devices",
        aliases: "手机 phone pairing 配对 权限 permission readonly full control",
    },
    SettingFieldDef {
        tab: "usage",
        target: "usage-outside",
        agent: None,
        cn: "数据与用量",
        en: "Data & usage",
        description_cn: "统计 ThreadTerm 外的提供商用量",
        description_en: "Include provider usage from outside ThreadTerm",
        aliases: "数据 data 用量 usage 历史 history outside provider",
    },
    SettingFieldDef {
        tab: "usage",
        target: "usage-providers",
        agent: None,
        cn: "用量提供商",
        en: "Usage providers",
        description_cn: "选择要读取本机历史的提供商",
        description_en: "Choose which providers' local history is read",
        aliases: "用量 usage providers history 历史 codex claude kimi grok",
    },
    SettingFieldDef {
        tab: "usage",
        target: "usage-week",
        agent: None,
        cn: "每周起始日",
        en: "Week starts on",
        description_cn: "设置用量周汇总起始日",
        description_en: "Set the first day used by weekly usage totals",
        aliases: "用量 usage 周 week monday sunday 星期一 星期日",
    },
    SettingFieldDef {
        tab: "usage",
        target: "usage-prices",
        agent: None,
        cn: "模型单价",
        en: "Model prices",
        description_cn: "覆盖每百万 token 的内置美元单价",
        description_en: "Override bundled USD prices per million tokens",
        aliases: "用量 usage 模型 model price pricing token 单价 价格",
    },
    SettingFieldDef {
        tab: "usage",
        target: "settings-auto-settle",
        agent: None,
        cn: "自动收尾",
        en: "Settle automatically",
        description_cn: "设置会话没动静多久后自动收尾",
        description_en: "Set how long quiet sessions wait before settling",
        aliases: "收尾 已收尾 已归档 归档 archive archived settled settle 自动归档",
    },
    SettingFieldDef {
        tab: "usage",
        target: "idle-release",
        agent: None,
        cn: "空闲会话释放",
        en: "Release idle sessions",
        description_cn: "设置空闲智能体进程自动停止的时间",
        description_en: "Set when idle agent processes are stopped automatically",
        aliases: "空闲 idle release stop process 释放 停止 进程",
    },
    SettingFieldDef {
        tab: "usage",
        target: "data-storage",
        agent: None,
        cn: "存储",
        en: "Storage",
        description_cn: "查看会话、项目、草稿和偏好所占存储",
        description_en: "Review storage used by sessions, projects, drafts and preferences",
        aliases: "存储 storage size 大小 database 数据库 cache 缓存",
    },
    SettingFieldDef {
        tab: "usage",
        target: "settings-export",
        agent: None,
        cn: "设置导入与导出",
        en: "Import & export settings",
        description_cn: "下载、验证或导入设置 JSON",
        description_en: "Download, validate or import settings JSON",
        aliases: "导入 import 导出 export",
    },
    SettingFieldDef {
        tab: "usage",
        target: "backup-diagnostics",
        agent: None,
        cn: "备份与诊断",
        en: "Backup & diagnostics",
        description_cn: "备份数据、导出诊断或校验备份",
        description_en: "Back up data, export diagnostics or verify a backup",
        aliases: "备份 backup diagnostics 诊断 verify 校验 restore 恢复",
    },
    SettingFieldDef {
        tab: "tools",
        target: "settings-tools",
        agent: None,
        cn: "工具",
        en: "Tools",
        description_cn: "配置会话内工具和权限",
        description_en: "Configure in-conversation tools and permissions",
        aliases: "工具 tools 文件 read write shell browser git web",
    },
    SettingFieldDef {
        tab: "tools",
        target: "tool-project",
        agent: None,
        cn: "外部工具项目",
        en: "External tool project",
        description_cn: "选择资源管理器和本地 Git 使用的项目",
        description_en: "Choose the project used by Explorer and local Git",
        aliases: "外部工具 external tools project 项目 explorer git",
    },
    SettingFieldDef {
        tab: "tools",
        target: "plugin-list",
        agent: None,
        cn: "插件",
        en: "Plugins",
        description_cn: "管理、重新加载或打开已安装插件目录",
        description_en: "Manage, reload or open the installed plugin directory",
        aliases: "插件 plugins",
    },
    indexed_field("background", "test-notification", "发送测试通知", "Send test notification", "测试通知 notification test toast"),
    indexed_field("background", "supervision-enabled", "监督", "Supervision", "会话监督 session supervision monitor 警示 warnings"),
    indexed_field("background", "supervision-minutes", "监督观察范围", "Supervision observation range", "检查范围 检查间隔 observation range supervision minutes"),
    indexed_field("background", "supervision-threshold", "监督提醒阈值", "Supervision alert threshold", "提醒次数 supervision alert threshold warnings"),
    indexed_field("terminal", "terminal-typography-link", "终端字体与字号", "Terminal font & size", "终端字太小 terminal font size typography 文字"),
    indexed_field("agents", "agents-check", "检查智能体", "Check agents", "检查 check refresh 重新检测 provider"),
    indexed_field("tools", "chatTools.ask", "提问", "Ask", "向用户提问 question ask user"),
    indexed_field("tools", "chatTools.sessionInfo", "会话信息", "Session info", "上下文 context session information"),
    indexed_field("tools", "chatTools.feedback", "反馈", "Feedback", "用户反馈 chat feedback"),
    indexed_field("tools", "chatTools.run", "运行工具", "Run tools", "运行 run terminal command"),
    indexed_field("tools", "chatTools.delegation", "任务委派", "Task delegation", "委派 子任务 delegation delegate subtask"),
    indexed_field("tools", "chatTools.autoWake", "子任务结束时通知主智能体", "Notify the main agent when a subtask ends", "自动唤醒 主智能体 subtask notify auto wake"),
    indexed_field("tools", "generated-ui-switch", "生成式界面", "Generated UI", "交互内容 生成卡片和图表 interactive content generated cards charts"),
    indexed_field("worktrees", "worktree-parent", "默认父文件夹", "Default parent folder", "工作树 目录 分支目录 worktree directory branch folder parent path"),
    indexed_field("worktrees", "worktree-prefix", "分支名前缀", "Branch name prefix", "工作树 分支命名 worktree branch naming prefix"),
    indexed_field("worktrees", "worktree-start", "默认起点", "Default start point", "工作树 远端跟踪分支 worktree remote tracking base branch"),
    indexed_field("worktrees", "worktree-save", "保存工作树偏好", "Save worktree preferences", "保存工作树设置 save worktree settings"),
];

fn dynamic_agent_fields(agents: &Value) -> Vec<SettingField> {
    agents_from_value(agents)
        .into_iter()
        .filter(|agent| agent["chat"] == true)
        .flat_map(|agent| {
            let id = string(agent, "id");
            let name = string(agent, "name");
            [
                SettingField {
                    tab: "agents",
                    target: format!("agent-status-{id}"),
                    agent: Some(id.into()),
                    cn: format!("{name} 状态"),
                    en: format!("{name} status"),
                    description_cn: "查看版本、登录状态和可执行文件路径".into(),
                    description_en: "Review version, sign-in status and executable path".into(),
                    aliases: format!("{id} {name} 状态 status version 版本 path 路径 login 登录"),
                },
                SettingField {
                    tab: "agents",
                    target: format!("agent-default-model-{id}"),
                    agent: Some(id.into()),
                    cn: format!("{name} 新会话默认模型"),
                    en: format!("{name} default model for new sessions"),
                    description_cn: "选择之后创建的聊天使用的模型".into(),
                    description_en: "Choose the model used by chats created later".into(),
                    aliases: format!("{id} {name} 默认模型 default model 新会话"),
                },
                SettingField {
                    tab: "agents",
                    target: format!("agent-advanced-{id}"),
                    agent: Some(id.into()),
                    cn: format!("{name} 高级"),
                    en: format!("{name} advanced"),
                    description_cn: "查看可执行文件、参数和版本诊断".into(),
                    description_en: "Review executable, arguments and version diagnostics".into(),
                    aliases: format!(
                        "{id} {name} 高级 advanced executable arguments 参数 diagnostics 诊断"
                    ),
                },
            ]
        })
        .collect()
}

fn agents_from_value(list: &Value) -> Vec<&Value> {
    items(list)
        .filter(|agent| !matches!(string(agent, "id"), "shell" | "custom"))
        .collect()
}

fn field_matches(field: &SettingField, query: &str) -> bool {
    format!(
        "{} {} {} {} {} {}",
        field.cn, field.en, field.description_cn, field.description_en, field.aliases, field.target
    )
    .to_lowercase()
    .contains(query)
}

fn matching_fields(query: &str, agents: &Value, peer: bool, windows: bool) -> Vec<SettingField> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut fields: Vec<_> = FIELDS
        .iter()
        .copied()
        .map(SettingField::from)
        .chain(dynamic_agent_fields(agents))
        // A field result must never lead to a page that this peer or platform
        // cannot open.  Search is a field finder, not an escape hatch around
        // the original tab access restrictions.
        .filter(|field| tab_available(field.tab, peer, windows))
        .filter(|field| field_matches(field, &query))
        .collect();
    fields.sort_by(|a, b| {
        let a_exact = a.cn.to_lowercase() == query || a.en.to_lowercase() == query;
        let b_exact = b.cn.to_lowercase() == query || b.en.to_lowercase() == query;
        b_exact.cmp(&a_exact).then_with(|| a.cn.cmp(&b.cn))
    });
    fields
}

#[derive(Clone, Copy)]
struct Tab {
    id: &'static str,
    en: &'static str,
    cn: &'static str,
    tint: u32,
    group: u8,
    /// Field names and common Chinese/English terms. Settings search is a
    /// field finder, so this deliberately includes terms users see in cards.
    aliases: &'static str,
}
const TABS: [Tab; 10] = [
    Tab {
        id: "appearance",
        en: "Appearance & language",
        cn: "外观与语言",
        tint: 0x1c1c1e,
        group: 0,
        aliases: "主题 theme 语言 language 外观",
    },
    Tab {
        id: "controls",
        en: "Shortcuts & input",
        cn: "快捷键与输入",
        tint: 0x8e8e93,
        group: 0,
        aliases: "快捷键 input 常用消息 quick messages 输入",
    },
    Tab {
        id: "background",
        en: "Notifications & background",
        cn: "通知与后台",
        tint: 0xff3b30,
        group: 0,
        aliases: "通知 notifications 提示音 sound 托盘 tray 启动 startup 后台 任务岛 taskbar 轻量",
    },
    Tab {
        id: "agents",
        en: "Agents",
        cn: "智能体",
        tint: 0x5856d6,
        group: 1,
        aliases: "智能体 agents 代理 proxy api key 密钥 模型 model 登录",
    },
    Tab {
        id: "tools",
        en: "Tools & plugins",
        cn: "工具与插件",
        tint: 0xaf52de,
        group: 1,
        aliases: "工具 tools 插件 plugins skills",
    },
    Tab {
        id: "terminal",
        en: "Terminal",
        cn: "终端",
        tint: 0x3a3a3c,
        group: 2,
        aliases: "终端 terminal shell 图标 icons conpty openconsole 补全 completion",
    },
    Tab {
        id: "browser",
        en: "Browser",
        cn: "浏览器",
        tint: 0x007aff,
        group: 2,
        aliases: "浏览器 browser 页面代码",
    },
    Tab {
        id: "devices",
        en: "Devices & connections",
        cn: "设备与连接",
        tint: 0x0a84ff,
        group: 2,
        aliases: "电脑 computer 手机 phone 网络 network 设备 connection",
    },
    Tab {
        id: "worktrees",
        en: "Worktrees",
        cn: "工作树",
        tint: 0,
        group: 3,
        aliases: "工作树 worktrees 分支目录 branch folder",
    },
    Tab {
        id: "usage",
        en: "Data & usage",
        cn: "数据与用量",
        tint: 0x30b0c7,
        group: 3,
        aliases: "数据 data 用量 usage 导入 export 隐私",
    },
];
/// Marks an issue whose text is a raw error (RPC, file system); the feedback line folds it into 技术细节.
const RAW_ISSUE: &str = "\u{1}";
fn raw_issue(error: impl std::fmt::Display) -> String {
    format!("{RAW_ISSUE}{error}")
}
fn tr<'a>(zh: bool, cn: &'a str, en: &'a str) -> &'a str {
    if zh { cn } else { en }
}
fn visible(t: Tab, peer: bool, windows: bool, zh: bool, query: &str) -> bool {
    !(peer && t.id == "devices")
        && (windows || t.id != "terminal")
        && format!("{} {} {}", tr(zh, t.cn, t.en), t.id, t.aliases)
            .to_lowercase()
            .contains(&query.trim().to_lowercase())
}
fn tab_available(id: &str, peer: bool, windows: bool) -> bool {
    TABS.iter()
        .find(|tab| tab.id == id)
        .is_some_and(|tab| visible(*tab, peer, windows, true, ""))
}
fn usage_detail_target(field: &SettingField) -> bool {
    field.tab == "usage" && field.target.starts_with("usage-")
}
fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn unsupported_settings_patch(error: &threadterm_client::RequestError) -> bool {
    error.code.as_deref() == Some("invalid_settings_patch")
        || error.message.contains("invalid_settings_patch")
}

pub struct Dialog {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    computers: Option<Entity<Computers>>,
    pub p: Palette,
    tab: &'static str,
    focus: FocusHandle,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    popup: Option<String>,
    popup_index: usize,
    popup_keyboard: bool,
    popup_position: Option<Bounds<Pixels>>,
    popup_scroll: ScrollHandle,
    popup_focus: FocusHandle,
    popup_triggers: HashMap<String, FocusHandle>,
    notes: HashMap<&'static str, Entity<gpui_kit::component::input::TextareaState>>,
    color_pickers: HashMap<String, Entity<gpui_kit::component::color_picker::ColorPickerState>>,
    data_poll: Option<Task<()>>,
    tool_git: Option<(Entity<threadterm_workbench::Workbench>, Subscription)>,
    browser_prefs: Option<crate::browser::Preferences>,
    fields: HashMap<String, Entity<InputState>>,
    background_sliders: HashMap<String, Entity<gpui_kit::base::slider::SliderState>>,
    resources: HashMap<&'static str, Value>,
    busy: std::collections::HashSet<&'static str>,
    saving: bool,
    appearance_writes: appearance_write::AppearanceWrites,
    revision: i64,
    issue: Option<String>,
    status: Option<String>,
    detail: Option<String>,
    agent_diagnostics_open: bool,
    agent_diagnostics_focus: FocusHandle,
    agent_check: Option<(Instant, agents::AgentCheck)>,
    confirmation: Option<(String, Value)>,
    draft: Value,
    search_target: Option<String>,
    search_row_focus: FocusHandle,
    search_flash: Option<Instant>,
    search_index: usize,
    body_scroll: ScrollHandle,
    nav_scroll: ScrollHandle,
    scroll_anchors: HashMap<String, ScrollAnchor>,
    agent_list_offset: Option<Point<Pixels>>,
    usage_detail: bool,
    data_page_offset: Option<Point<Pixels>>,
    closing: bool,
    typography_controls: typography::TypographyControls,
}

impl Dialog {
    fn setting_computer_name(&self, cx: &App) -> String {
        self.shell
            .upgrade()
            .and_then(|shell| {
                shell
                    .read(cx)
                    .machine
                    .as_ref()
                    .map(|machine| machine.name.clone())
            })
            .unwrap_or_else(|| {
                std::env::var("COMPUTERNAME").unwrap_or_else(|_| {
                    tr(self.store.read(cx).zh(), "本机", "This computer").into()
                })
            })
    }
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        computers: Option<Entity<Computers>>,
        p: Palette,
        initial: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let zh = store.read(cx).zh();
        let search = cx.new(|cx| {
            InputState::new(w, cx).placeholder(tr(
                zh,
                "搜索设置，例如“代理”",
                "Search settings, for example “proxy”",
            ))
        });
        let mut subs = vec![
            cx.subscribe(&store, |s, store, e: &StoreEvent, cx| {
                if let StoreEvent::Runtime(event) = e {
                    s.agent_check_event(event, cx);
                    if let Some((wb, _)) = &s.tool_git {
                        wb.update(cx, |wb, cx| wb.on_runtime_event(event, cx));
                    }
                    match (s.tab, event.event.as_str(), event.data["kind"].as_str()) {
                        ("agents", "state.changed", Some("providers")) => {
                            s.load("provider.list", cx)
                        }
                        ("devices", "state.changed", Some(kind))
                            if kind.starts_with("device") || kind.starts_with("remote") =>
                        {
                            s.load("device.status", cx);
                            s.load("device.list", cx)
                        }
                        ("usage", "state.changed", Some("settings"))
                            if !s.busy.contains("ledger-write") =>
                        {
                            s.load("usage.ledger.settings", cx)
                        }
                        ("tools", "state.changed", Some("plugins")) => s.load("plugin.list", cx),
                        _ => {}
                    }
                }
                if matches!(e, StoreEvent::Ready) && s.agent_check.take().is_some() {
                    cx.notify();
                }
                if matches!(e, StoreEvent::Changed) {
                    if s.tab == "agents" {
                        s.check_installs(cx);
                    }
                    s.revision = s.revision.max(store.read(cx).settings.revision);
                    if s.tab == "appearance" {
                        s.update_appearance_preview(cx);
                    }
                    cx.notify()
                }
            }),
            cx.subscribe(&search, |s, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    s.search_index = 0;
                    s.search_target = None;
                    cx.notify()
                }
            }),
        ];
        subs.extend(typography::observe(cx));
        subs.push(cx.on_release(|_, cx| typography::cancel_preview(cx)));
        let revision = store.read(cx).settings.revision;
        let mut s = Self {
            store,
            shell,
            computers,
            p,
            tab: "appearance",
            focus,
            search,
            _subscriptions: subs,
            popup: None,
            popup_index: 0,
            popup_keyboard: false,
            popup_position: None,
            popup_scroll: ScrollHandle::new(),
            popup_focus: cx.focus_handle(),
            popup_triggers: HashMap::new(),
            fields: HashMap::new(),
            background_sliders: HashMap::new(),
            browser_prefs: None,
            tool_git: None,
            color_pickers: HashMap::new(),
            data_poll: None,
            notes: HashMap::new(),
            resources: HashMap::new(),
            busy: Default::default(),
            saving: false,
            appearance_writes: Default::default(),
            revision,
            issue: None,
            status: None,
            detail: None,
            agent_diagnostics_open: false,
            agent_diagnostics_focus: cx.focus_handle(),
            agent_check: None,
            confirmation: None,
            draft: json!({}),
            search_target: None,
            search_row_focus: cx.focus_handle(),
            search_flash: None,
            search_index: 0,
            body_scroll: ScrollHandle::new(),
            nav_scroll: ScrollHandle::new(),
            scroll_anchors: HashMap::new(),
            agent_list_offset: None,
            usage_detail: false,
            data_page_offset: None,
            closing: false,
            typography_controls: Default::default(),
        };
        s.activate(initial, cx);
        // Field search spans every page, including per-agent status/default/
        // advanced fields, before the user has opened the Agents page.
        s.load("provider.list", cx);
        s
    }
    fn activate(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id != self.tab {
            self.end_colors(cx);
            if self.tab == "appearance" {
                typography::cancel_preview(cx);
            }
            self.body_scroll.set_offset(Default::default());
            self.draft["confirmClearBrowser"] = json!(false);
        }
        let id = match id {
            "plugins" => "tools",
            "computers" | "mobile" => "devices",
            "data" => "usage",
            other => other,
        };
        self.tab = TABS
            .iter()
            .find(|t| {
                t.id == id && visible(**t, self.store.read(cx).is_peer(), cfg!(windows), true, "")
            })
            .map_or("appearance", |t| t.id);
        if self.tab != "usage" {
            self.usage_detail = false;
            self.data_page_offset = None;
        }
        self.issue = None;
        self.status = None;
        self.popup = None;
        self.agent_diagnostics_open = false;
        self.confirmation = None;
        self.data_poll = (self.tab == "usage").then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(5))
                        .await;
                    if this
                        .update(cx, |s, cx| s.load("session.processes", cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        if self.tab == "agents" {
            self.load_install_runs(cx);
            self.check_installs(cx);
        }
        if self.tab == "usage" {
            self.run(
                "runtime.snapshot",
                json!({}),
                "setting-count",
                |s, snapshot, _| {
                    let count = snapshot["settings"]
                        .as_object()
                        .map(|m| m.keys().filter(|k| k.as_str() != "revision").count());
                    s.resources.insert("setting-count", json!(count));
                },
                cx,
            );
        }
        for &method in match self.tab {
            "terminal" => &["terminal.host"][..],
            "agents" => &["provider.list"][..],
            "tools" => &["plugin.list"][..],
            "usage" => &[
                "data.status",
                "session.processes",
                "usage.ledger.settings",
                "usage.ledger.sources",
            ][..],
            "devices" => &["device.status", "device.list"][..],
            _ => &[][..],
        } {
            self.load(method, cx)
        }
        cx.notify()
    }
    fn scroll_anchor(&mut self, target: &str) -> ScrollAnchor {
        self.scroll_anchors
            .entry(target.to_owned())
            .or_insert_with(|| ScrollAnchor::for_handle(self.body_scroll.clone()))
            .clone()
    }

    fn indexed_card(&mut self, target: &str, card: Div) -> Div {
        let anchor = self.scroll_anchor(target);
        let highlighted = self.target_is(target);
        let selected = self.search_target.as_deref() == Some(target);
        let primary = self.p.primary;
        let focus = self.search_row_focus.clone();
        div().child(
            card.id(SharedString::from(format!("settings-anchor-{target}")))
                .anchor_scroll(Some(anchor))
                .when(selected, |card| card.track_focus(&focus))
                .when(highlighted, |card| card.border_2().border_color(primary)),
        )
    }

    fn open_field(
        &mut self,
        field: SettingField,
        result_index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_target = Some(field.target.clone());
        let flash_started = Instant::now();
        self.search_flash = Some(flash_started);
        self.search_index = result_index;
        if let Some(agent) = field.agent.clone() {
            if self.detail.as_deref() != Some(&agent) {
                self.agent_list_offset = Some(self.body_scroll.offset());
            }
            self.detail = Some(agent);
        }
        self.usage_detail = usage_detail_target(&field);
        if field.target.starts_with("grok-proxy-") && field.target != "grok-proxy-mode" {
            self.draft["proxyMode"] = json!("custom");
        }
        match field.target.as_str() {
            "auth-project" | "auth-location" => {
                self.draft["authMethod"] = json!("agent-platform");
            }
            "auth-secret" => {
                self.draft["authMethod"] = json!("gemini-api-key");
            }
            _ => {}
        }
        self.activate(field.tab, cx);
        let anchor = self.scroll_anchor(&field.target);
        anchor.scroll_to(w, cx);
        let window = w.window_handle();
        let rendered_anchor = anchor.clone();
        let target = field.target;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |settings, cx| {
                    if settings.search_target.as_deref() != Some(target.as_str()) {
                        return;
                    }
                    rendered_anchor.scroll_to(window, cx);
                    let focus = settings.fields.get(&target).map(|field| field.read(cx).focus_handle(cx))
                        .or_else(|| settings.popup_triggers.get(&target).cloned())
                        .unwrap_or_else(|| settings.search_row_focus.clone());
                    focus.focus(window, cx);
                });
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.search_flash == Some(flash_started) {
                    s.search_flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// A file written for the user: the muted status line, the path as they would type it (standard §5).
    fn saved_to(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let zh = self.store.read(cx).zh();
        let path = crate::shell::menus::display_path(&path.display().to_string());
        self.issue = None;
        self.status = Some(if zh { format!("已保存到 {path}") } else { format!("Saved to {path}") });
    }
    fn target_is(&self, id: &str) -> bool {
        self.search_target.as_deref() == Some(id)
            && self
                .search_flash
                .is_some_and(|started| started.elapsed() < Duration::from_millis(1400))
    }
    fn open_terminal_typography(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_field(
            SettingField {
                tab: "appearance",
                target: "typography-terminal-font".into(),
                agent: None,
                cn: String::new(),
                en: String::new(),
                description_cn: String::new(),
                description_en: String::new(),
                aliases: String::new(),
            },
            0,
            w,
            cx,
        );
    }
    fn settle_preferences(&mut self, zh: bool, cx: &mut Context<Self>) -> Div {
        use crate::shell::settle::{AUTO_SETTLE_CHOICES, AUTO_SETTLE_KEY, auto_settle_days, auto_settle_patch, quiet_days_label};
        let current = auto_settle_days(self.store.read(cx).settings.extra.get(AUTO_SETTLE_KEY));
        let card = card(self.p).child(row().child(labels(
            tr(zh, "自动收尾", "Settle automatically"),
            tr(zh, "停止没动静的会话，移到侧栏「已收尾」。", "Stop quiet sessions and move them to Settled in the sidebar."),
            self.p,
        )).child(self.select(
            "auto-settle-days",
            AUTO_SETTLE_CHOICES.into_iter().map(|days| (days.to_string(), quiet_days_label(days, zh))).collect(),
            &current.to_string(),
            |settings, value, _, cx| {
                if let Some(patch) = value.parse().ok().and_then(auto_settle_patch) {
                    settings.patch(patch, cx);
                }
            },
            cx,
        )));
        self.indexed_card("settings-auto-settle", card)
    }
    fn resource(&self, key: &str) -> &Value {
        self.resources.get(key).unwrap_or(&Value::Null)
    }
    fn load(&mut self, method: &'static str, cx: &mut Context<Self>) {
        self.call(method, json!({}), method, cx)
    }
    fn call(
        &mut self,
        method: &'static str,
        params: Value,
        key: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.run(
            method,
            params,
            key,
            move |s, v, cx| {
                if key == "usage.ledger.settings" {
                    s.receive_ledger(v);
                    return;
                }
                s.resources.insert(key, v);
                if key == "provider.list" {
                    s.check_installs(cx);
                }
            },
            cx,
        )
    }
    fn run(
        &mut self,
        method: &'static str,
        params: Value,
        key: &'static str,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.busy.insert(key) {
            return;
        }
        self.issue = None;
        let req = self.store.read(cx).request(method, params);
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = this.update(cx, |s, cx| {
                s.busy.remove(key);
                match result {
                    Ok(v) => done(s, v, cx),
                    Err(e) => s.issue = Some(raw_issue(e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify()
    }
    fn patch(&mut self, patch: Value, cx: &mut Context<Self>) {
        self.patch_then(patch, |_, _| {}, cx)
    }
    fn patch_then(
        &mut self,
        patch: Value,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.patch_then_or(
            patch,
            done,
            |s, error| s.issue = Some(raw_issue(error)),
            cx,
        );
    }
    fn patch_then_or(
        &mut self,
        patch: Value,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        failed: impl FnOnce(&mut Self, threadterm_client::RequestError) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.issue = None;
        let req = self.store.read(cx).update_settings(patch, self.revision);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = store.update(cx, |store, cx| {
                if let Ok(v) = &result
                    && let Ok(settings) =
                        serde_json::from_value::<threadterm_client::protocol::Settings>(v.clone())
                    && settings.revision >= store.settings.revision
                {
                    store.settings = settings;
                    cx.emit(StoreEvent::Changed);
                } else {
                    store.reload(false, cx)
                }
            });
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                match result {
                    Ok(v) => {
                        if let Some(rev) = v["revision"].as_i64() {
                            s.revision = rev
                        }
                        done(s, cx);
                    }
                    Err(e) => failed(s, e),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    fn close(&self, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.shell.update(cx, |s, cx| s.close_settings(w, cx));
    }
    pub(crate) fn begin_close(&mut self, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
    }
    fn back_to_agent_list(&mut self, cx: &mut Context<Self>) {
        if self.detail.take().is_none() {
            return;
        }
        self.agent_diagnostics_open = false;
        if let Some(offset) = self.agent_list_offset.take() {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let _ = this.update(cx, |settings, _| settings.body_scroll.set_offset(offset));
            })
            .detach();
        }
        cx.notify();
    }
    fn open_usage_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != "usage" || self.usage_detail {
            return;
        }
        self.data_page_offset = Some(self.body_scroll.offset());
        self.body_scroll.set_offset(Default::default());
        self.usage_detail = true;
        self.search_target = None;
        self.search_flash = None;
        self.popup_trigger_focus("settings-usage-back", cx).focus(window, cx);
        cx.notify();
    }
    fn back_to_data_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != "usage" || !self.usage_detail {
            return;
        }
        self.usage_detail = false;
        self.popup_trigger_focus("settings-usage-open", cx).focus(window, cx);
        if let Some(offset) = self.data_page_offset.take() {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let _ = this.update(cx, |settings, _| settings.body_scroll.set_offset(offset));
            })
            .detach();
        }
        cx.notify();
    }
}

impl Render for Dialog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let mac_tokens: mac::Tokens = p.into();
        let motion_duration =
            motion::preference(&self.appearance_preference_store(cx).read(cx).settings)
                .duration_ms(cx.reduce_motion());
        if self.closing {
            let viewport = w.viewport_size();
            return crate::fade_overlay_out(
                "settings-close",
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(black().opacity(mac::SCRIM_OPACITY))
                    .child(
                        div()
                            .w(px((f32::from(viewport.width) * 0.9).min(880.)))
                            .h(px((f32::from(viewport.height) * 0.9).min(610.)))
                            .bg(p.bg)
                            .border_1()
                            .border_color(p.border),
                    ),
                motion_duration,
            )
            .into_any_element();
        }
        let search_focus_visible =
            self.search.read(cx).focus_handle(cx).is_focused(w) && w.last_input_was_keyboard();
        let zh = self.store.read(cx).zh();
        let computer_name = self.setting_computer_name(cx);
        let peer = self.store.read(cx).is_peer();
        let scope_label = if peer {
            tr(zh, "远程电脑", "Remote computer")
        } else {
            tr(zh, "本机", "This computer")
        };
        let machine_context = if computer_name == scope_label {
            scope_label.to_owned()
        } else {
            format!("{scope_label} · {computer_name}")
        };
        let query = self.search.read(cx).value();
        let field_results =
            matching_fields(&query, self.resource("provider.list"), peer, cfg!(windows));
        let tabs: Vec<_> = TABS
            .into_iter()
            .filter(|t| visible(*t, peer, cfg!(windows), zh, &query))
            .collect();
        let title = TABS
            .iter()
            .find(|t| t.id == self.tab)
            .map(|t| tr(zh, t.cn, t.en))
            .unwrap_or("");
        let agent_header = (self.tab == "agents")
            .then(|| self.detail.as_deref())
            .flatten()
            .and_then(|id| {
                items(self.resource("provider.list"))
                    .find(|agent| string(agent, "id") == id)
                    .map(|agent| (id.to_owned(), string(agent, "name").to_owned()))
            });
        let body = match self.tab {
            "controls" => self.controls(zh, w, cx),
            "background" => self.controls(zh, w, cx),
            "terminal" => self.terminal(zh, w, cx),
            "browser" => self.browser(zh, w, cx),
            "worktrees" => self.worktree_preferences(zh, w, cx),
            "agents" => self.agents(zh, w, cx),
            "tools" => column()
                .child(self.tools(zh, w, cx))
                .child(self.plugins(zh, cx)),
            "devices" => column()
                .child(self.computers_tab())
                .child(self.mobile(zh, w, cx)),
            "usage" if self.usage_detail => column().child(self.usage(zh, w, cx)),
            "usage" => {
                let p = self.p;
                let usage_focus = self.popup_trigger_focus("settings-usage-open", cx);
                column()
                    .child(
                        mac::group(mac_tokens)
                            .child(
                                mac::group_row()
                                    .id("settings-usage-open")
                                    .accessibility_id("settings-usage-open")
                                    .role(Role::Button)
                                    .aria_label(tr(zh, "用量设置", "Usage settings"))
                                    .track_focus(&usage_focus)
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .rounded_t(px(mac::radius::GROUP - 1.))
                                    .hover(move |row| row.bg(p.fill_hover))
                                    .active(move |row| row.bg(p.fill_selected))
                                    .focus_visible(move |row| mac::focus_ring(row, mac_tokens))
                                    .on_click(cx.listener(|settings, _, window, cx| {
                                        settings.open_usage_page(window, cx)
                                    }))
                                    // The two rows go to different places: this one opens a Settings page, the next
                                    // closes Settings for the statistics page (owner 12-01 detail pass).
                                    .child(labels(
                                        tr(zh, "用量设置", "Usage settings"),
                                        tr(
                                            zh,
                                            "提供商历史、周汇总和模型单价",
                                            "Provider history, weekly totals and model prices",
                                        ),
                                        p,
                                    )),
                            )
                            .child(mac::inset_separator(mac_tokens))
                            .child(
                                mac::group_row()
                                    .id("settings-usage-statistics")
                                    .accessibility_id("settings-usage-statistics")
                                    .role(Role::Button)
                                    .aria_label(tr(zh, "打开用量统计", "Open usage statistics"))
                                    .focusable()
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .rounded_b(px(mac::radius::GROUP - 1.))
                                    .text_color(p.muted)
                                    .hover(move |row| row.text_color(p.text).underline())
                                    .active(move |row| row.bg(p.fill_selected))
                                    .focus_visible(move |row| mac::focus_ring(row, mac_tokens))
                                    .on_click(cx.listener(|settings, _, window, cx| {
                                        let _ = settings.shell.update(cx, |shell, cx| {
                                            shell.close_settings(window, cx);
                                            shell.show_page(crate::shell::Page::Usage, window, cx);
                                        });
                                    }))
                                    .child(icon("chart-column", 15., p.muted))
                                    .child(div().flex_1().min_w_0().child(tr(
                                        zh,
                                        "打开用量统计",
                                        "Open usage statistics",
                                    ))),
                            ),
                    )
                    .child(self.settle_preferences(zh, cx))
                    .child(self.data(zh, w, cx))
            }
            _ => self.appearance(zh, w, cx),
        };
        let nav =
            div()
                .id("settings-nav")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.nav_scroll)
                .px(px(10.))
                .when(!field_results.is_empty(), |nav| {
                    nav.child(hint(
                        tr(zh, "匹配的设置字段", "Matching settings fields"),
                        p,
                    ))
                    .children(field_results.iter().enumerate().map(|(index, field)| {
                        let field = field.clone();
                        let active = self.search_target.as_deref() == Some(field.target.as_str())
                            || (self.search_target.is_none() && index == self.search_index);
                        let target = field.target.clone();
                        let name = if zh {
                            field.cn.clone()
                        } else {
                            field.en.clone()
                        };
                        let description = if zh {
                            field.description_cn.clone()
                        } else {
                            field.description_en.clone()
                        };
                        div()
                            .id(format!("settings-field-{target}"))
                            .accessibility_id(format!("settings-field-{target}"))
                            .role(Role::Button)
                            .tab_stop(true)
                            .aria_label(name.clone())
                            .cursor_pointer()
                            .focusable()
                            .rounded(px(mac::radius::ROW))
                            .px(px(8.))
                            .py(px(6.))
                            .mb(px(3.))
                            .when(active, |d| d.bg(p.fill_selected))
                            .when(!active, |d| d.hover(move |d| d.bg(p.fill_hover)))
                            .focus_visible(move |d| mac::focus_ring(d, mac_tokens))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.open_field(field.clone(), index, w, cx)
                            }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .when(!description.is_empty(), |result| result.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(description),
                            ))
                    }))
                })
                .when(!field_results.is_empty(), |nav| {
                    nav.child(div().h(px(1.)).bg(mac_tokens.hairline()).my(px(7.)))
                })
                .children(tabs.iter().enumerate().map(|(i, t)| {
                    let t = *t;
                    let active = t.id == self.tab;
                    let name = tr(zh, t.cn, t.en);
                    let id = format!("settings-tab-{}", t.id);
                    let focus_key = id.clone();
                    let tab_focus = self.popup_trigger_focus(&focus_key, cx);
                    let tint = if t.id == "worktrees" { p.muted } else { rgb(t.tint).into() };
                    div()
                        .id(SharedString::from(id.clone()))
                        .accessibility_id(id)
                        .role(Role::Tab)
                        .aria_selected(active)
                        .aria_label(name)
                        .track_focus(&tab_focus)
                        .h(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(8.))
                        .when(i > 0 && tabs[i - 1].group != t.group, |v| v.mt(px(10.)))
                        .rounded(px(6.))
                        .focusable()
                        .focus_visible(move |row| mac::focus_ring(row, mac_tokens))
                        .cursor_pointer()
                        .when(active, |v| {
                            v.bg(mac_tokens.accent_fill()).text_color(p.on_accent)
                        })
                        .when(!active, |v| v.hover(move |s| s.bg(p.fill_hover)))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.popup_trigger_focus(&focus_key, cx).focus(w, cx);
                            if t.id == "usage" {
                                s.usage_detail = false;
                                s.data_page_offset = None;
                            }
                            s.activate(t.id, cx)
                        }))
                        .child(
                            div()
                                .size(px(20.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(white().opacity(if p.dark { 0.12 } else { 0.22 }))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(
                                        tint.blend(white().opacity(0.14).into()),
                                        0.,
                                    ),
                                    linear_color_stop(tint, 1.),
                                ))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    if t.id == "worktrees" {
                                        icon("git-branch", 13., white())
                                    } else {
                                        svg()
                                        .path(match t.id {
                                            "background" => "settings/bell.svg".into(),
                                            "devices" => "settings/computers.svg".into(),
                                            _ => format!("settings/{}.svg", t.id),
                                        })
                                        .size(px(13.))
                                        .text_color(white())
                                    },
                                ),
                        )
                        .child(name)
                }))
                .when(tabs.is_empty() && field_results.is_empty(), |d| {
                    d.child(hint(tr(zh, "没有匹配的设置", "No matching settings"), p))
                });
        let side = mac::edge_fill(
            div()
                .w(px(if f32::from(w.viewport_size().width) < 760. {
                    170.
                } else {
                    228.
                }))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .border_r_1()
                .border_color(p.border)
                .bg(p.sidebar)
                .child(
                    mac::field(mac_tokens)
                        .when(search_focus_visible, |field| {
                            mac::focus_ring(field, mac_tokens)
                        })
                        .mx(px(10.))
                        .mt(px(9.))
                        .mb(px(10.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("search", 14., p.muted))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.search)
                                    .appearance(false)
                                    .accessibility_id("settings-search"),
                            ),
                        )
                        .when(!query.is_empty(), |field| {
                            field.child(
                                mac::icon_button(
                                    "settings-search-clear",
                                    tr(zh, "清除搜索", "Clear search"),
                                    mac_tokens,
                                    icon("x", 12., p.muted),
                                )
                                // Inside a 28 px field (26 px within its hairline): the dense-row 22 px size (standard §1).
                                .w(px(22.))
                                .h(px(22.))
                                .mr(px(-4.))
                                .on_click(cx.listener(
                                    |s, _, w, cx| {
                                        s.search
                                            .update(cx, |search, cx| search.set_value("", w, cx));
                                        s.search_index = 0;
                                        s.search_target = None;
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .child(
                    div()
                        .id("settings-machine-context")
                        .accessibility_id("settings-machine-context")
                        .role(Role::Label)
                        .aria_label(machine_context.clone())
                        .tooltip(move |window, cx| {
                            crate::tooltip(machine_context.clone(), window, cx)
                        })
                        .mx(px(10.))
                        .mt(px(2.))
                        .mb(px(8.))
                        .px(px(8.))
                        .min_h(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(div().flex_none().child(icon("monitor", 13., p.muted)))
                        .child(div().flex_none().child(scope_label))
                        // The local machine is often named 本机 itself: say it once (owner 12-01: 「本机 本机」).
                        .when(computer_name != scope_label, |context| {
                            context.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_height(px(15.))
                                    .text_color(p.text)
                                    .truncate()
                                    .child(computer_name),
                            )
                        }),
                )
                .child(nav),
            mac::radius::WINDOW,
            0.,
            mac::Edge::Left,
        );
        let mut header_title = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(15.));
        if let Some((agent_id, agent_name)) = agent_header {
            header_title = header_title
                .child(
                    div()
                        .id("settings-agent-back")
                        .accessibility_id("settings-agent-back")
                        .role(Role::Button)
                        .tab_stop(true)
                        .aria_label(tr(zh, "返回智能体列表", "Back to agents"))
                        .cursor_pointer()
                        .rounded(px(5.))
                        .px(px(4.))
                        .text_color(p.muted)
                        .hover(move |button| button.text_color(p.text).underline())
                        .on_click(cx.listener(|settings, _, _, cx| settings.back_to_agent_list(cx)))
                        .child(tr(zh, "智能体", "Agents")),
                )
                .child(div().text_color(p.faint).child("/"))
                .child(crate::tile(&agent_id, 18., &p))
                .child(div().min_w_0().truncate().child(agent_name));
        } else if self.tab == "usage" && self.usage_detail {
            let back_focus = self.popup_trigger_focus("settings-usage-back", cx);
            header_title = header_title
                .child(
                    div()
                        .id("settings-usage-back")
                        .accessibility_id("settings-usage-back")
                        .role(Role::Button)
                        .track_focus(&back_focus)
                        .tab_stop(true)
                        .aria_label(tr(zh, "返回数据与用量", "Back to Data & usage"))
                        .cursor_pointer()
                        .rounded(px(5.))
                        .px(px(4.))
                        .text_color(p.muted)
                        .hover(move |button| button.text_color(p.text).underline())
                        .focus_visible(move |button| mac::focus_ring(button, mac_tokens))
                        .on_click(cx.listener(|settings, _, window, cx| settings.back_to_data_page(window, cx)))
                        .child(tr(zh, "数据与用量", "Data & usage")),
                )
                .child(div().text_color(p.faint).child("/"))
                .child(
                    div()
                        .id("settings-usage-breadcrumb")
                        .accessibility_id("settings-usage-breadcrumb")
                        .role(Role::Label)
                        .aria_label(tr(zh, "用量", "Usage"))
                        .child(tr(zh, "用量", "Usage")),
                );
        } else {
            header_title = header_title.child(title);
        }
        let viewport = w.viewport_size();
        let viewport_height = f32::from(viewport.height);
        let preferred_height = (viewport_height * 0.9).min(610.);
        // The native caption controls sit above the scrim. Leave them their
        // own strip when a short viewport would put them over the close button.
        let caption_inset = if (viewport_height - preferred_height) / 2. < mac::CAPTION_SIZE {
            mac::CAPTION_SIZE
        } else {
            0.
        };
        let dialog_height = preferred_height.min((viewport_height * 0.95 - caption_inset).max(0.));
        // A raw error keeps a one-line summary in view and its text under 技术细节 + 复制 (standard §5).
        let feedback = self.issue.clone().or_else(|| self.status.clone()).map(|message| {
            let failed = self.issue.is_some();
            let raw = self.issue.as_deref().and_then(|issue| issue.strip_prefix(RAW_ISSUE)).map(str::to_owned);
            let summary: SharedString = if raw.is_some() {
                tr(zh, "没有完成。原因见技术细节。", "That did not finish. See the technical details.").into()
            } else {
                message.into()
            };
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .id("settings-feedback")
                        .accessibility_id("settings-feedback")
                        .role(if failed { Role::Alert } else { Role::Status })
                        .text_color(if failed { p.danger } else { p.muted })
                        .aria_label(summary.clone())
                        .child(summary),
                )
                .when_some(raw, |d, raw| {
                    d.child(mac::technical_details_keyed("settings-feedback-technical", raw, zh, mac_tokens, w, cx))
                })
        });
        crate::fade_overlay_with_duration(
            "settings-open",
            div()
                .id("settings-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .pt(px(caption_inset))
                .bg(black().opacity(mac::SCRIM_OPACITY))
                .on_click(cx.listener(|s, _, w, cx| s.close(w, cx)))
                .child(
                    mac::window(mac_tokens)
                        .id("settings-window")
                        .relative()
                        .role(Role::Dialog)
                        .aria_label(tr(zh, "设置", "Settings"))
                        .tab_group()
                        .track_focus(&self.focus)
                        .occlude()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                            let key = e.keystroke.key.as_str();
                            if key == "escape" {
                                if let Some(id) = s.popup.take() {
                                    s.popup_position = None;
                                    if let Some(focus) = s.popup_triggers.get(&id) {
                                        focus.focus(w, cx);
                                    }
                                    cx.notify()
                                } else if s.cancel_browser_clear(w, cx) {
                                } else if s.tool_git.take().is_some()
                                    || s.confirmation.take().is_some()
                                {
                                    cx.notify()
                                } else if s.draft["confirmIdentityReset"] == true || !s.draft["forceTool"].is_null() {
                                    // A destructive confirmation closes by Esc without acting (standard §6), not the window.
                                    s.draft["confirmIdentityReset"] = json!(false);
                                    s.draft["forceTool"] = Value::Null;
                                    cx.notify()
                                } else if s.tab == "appearance"
                                    && s.dismiss_appearance_editor(w, cx)
                                {
                                } else if s.tab == "agents" && s.agent_diagnostics_open {
                                    s.agent_diagnostics_open = false;
                                    s.agent_diagnostics_focus.focus(w, cx);
                                    cx.notify();
                                } else if s.tab == "agents" && s.detail.is_some() {
                                    s.back_to_agent_list(cx)
                                } else if s.tab == "usage" && s.usage_detail {
                                    s.back_to_data_page(w, cx)
                                } else if !s.search.read(cx).value().is_empty() {
                                    s.search
                                        .update(cx, |search, cx| search.set_value("", w, cx));
                                    s.search_index = 0;
                                    s.search_target = None;
                                    cx.notify()
                                } else {
                                    s.close(w, cx)
                                }
                                cx.stop_propagation();
                                return;
                            }
                            if let Some(k) = s.popup.clone().filter(|k| {
                                matches!(k.as_str(), "showMainWindow" | "floatLastSession")
                            }) {
                                s.capture_shortcut(&k, &e.keystroke, w, cx);
                                cx.stop_propagation();
                                return;
                            }
                            if s.popup.is_some() {
                                return;
                            }
                            if !field_results.is_empty()
                                && s.search.read(cx).focus_handle(cx).is_focused(w)
                            {
                                match key {
                                    "down" => {
                                        s.search_index = (s.search_index + 1) % field_results.len();
                                        s.search_target = None;
                                        s.search_flash = None;
                                        s.nav_scroll.scroll_to_item(s.search_index + 1);
                                    }
                                    "up" => {
                                        s.search_index = (s.search_index + field_results.len() - 1)
                                            % field_results.len();
                                        s.search_target = None;
                                        s.search_flash = None;
                                        s.nav_scroll.scroll_to_item(s.search_index + 1);
                                    }
                                    "enter" => s.open_field(
                                        field_results[s.search_index].clone(),
                                        s.search_index,
                                        w,
                                        cx,
                                    ),
                                    _ => return,
                                }
                                cx.notify();
                                cx.stop_propagation();
                                return;
                            }
                            let focused_tab = tabs.iter().position(|tab| {
                                s.popup_triggers
                                    .get(&format!("settings-tab-{}", tab.id))
                                    .is_some_and(|focus| focus.is_focused(w))
                            });
                            if (focused_tab.is_none() && !s.focus.is_focused(w)) || tabs.is_empty()
                            {
                                return;
                            }
                            let n = tabs.len();
                            let i = focused_tab
                                .or_else(|| tabs.iter().position(|t| t.id == s.tab))
                                .unwrap_or(n - 1);
                            let next = match key {
                                "down" => (i + 1) % n,
                                "up" => (i + n - 1) % n,
                                "home" => 0,
                                "end" => n - 1,
                                _ => return,
                            };
                            s.activate(tabs[next].id, cx);
                            s.popup_trigger_focus(&format!("settings-tab-{}", tabs[next].id), cx)
                                .focus(w, cx);
                            cx.stop_propagation();
                        }))
                        .w(px((f32::from(viewport.width) * 0.9).min(880.)))
                        .h(px(dialog_height))
                        .overflow_hidden()
                        .flex()
                        .bg(p.bg)
                        .text_color(p.text)
                        .text_size(px(13.))
                        .child(side)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .h(px(46.))
                                        .flex_none()
                                        // The title starts where the cards do (the body's 28 px).
                                        .pl(px(28.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(header_title)
                                        .child(
                                            mac::close_button(
                                                "settings-close",
                                                tr(zh, "关闭设置", "Close settings"),
                                                mac_tokens,
                                                mac::radius::WINDOW,
                                            )
                                            .accessibility_id("settings-close")
                                            .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
                                        ),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            div()
                                                .id(format!("settings-body-{}", self.tab))
                                                .size_full()
                                                .overflow_y_scroll()
                                                .track_scroll(&self.body_scroll)
                                                .pl(px(28.))
                                                .pr(px(39.))
                                                .pt(px(4.))
                                                .pb(px(28.))
                                                .children(feedback)
                                                .child(body),
                                        )
                                        .child(
                                            div().absolute().inset_0().child(
                                                Scrollbar::vertical(&self.body_scroll)
                                                    .viewport_from_layout()
                                                    .styles(|s| {
                                                        s.track(|track| track.width(px(11.)))
                                                    }),
                                            ),
                                        ),
                                ),
                        )
                        .when_some(self.tool_git.as_ref().map(|(v, _)| v.clone()), |v, wb| {
                            v.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .occlude()
                                    .bg(p.bg)
                                    .flex()
                                    .flex_col()
                                    .child(
                                        row()
                                            .p(px(12.))
                                            .child(tr(zh, "文件与更改", "Files and changes"))
                                            .child(
                                                button(
                                                    "tool-git-close",
                                                    tr(zh, "关闭", "Close"),
                                                    p,
                                                )
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.tool_git = None;
                                                    cx.notify()
                                                })),
                                            ),
                                    )
                                    .child(div().flex_1().min_h_0().child(wb)),
                            )
                        }),
                ),
            motion_duration,
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SettingField, TABS, json, matching_fields, unsupported_settings_patch, usage_detail_target,
        visible,
    };
    use threadterm_client::RequestError;

    #[test]
    fn settings_patch_rejection_accepts_legacy_and_structured_runtime_errors() {
        let error = |code: &str, message: &str| RequestError {
            code: Some(code.into()),
            message: message.into(),
        };
        assert!(unsupported_settings_patch(&error(
            "invalid_request",
            "invalid_settings_patch"
        )));
        assert!(unsupported_settings_patch(&error(
            "invalid_settings_patch",
            "Unknown setting"
        )));
        assert!(!unsupported_settings_patch(&error(
            "revision_conflict",
            "Settings changed"
        )));
    }

    #[test]
    fn nav_matches_the_active_locale_and_wire_ids() {
        assert!(visible(TABS[1], false, true, true, "  INPUT  "));
        assert!(visible(TABS[1], false, true, true, "快捷"));
        assert!(visible(TABS[1], false, true, false, TABS[1].id));
    }

    #[test]
    fn nav_matches_localized_names_wire_ids_and_bilingual_aliases() {
        assert!(visible(TABS[1], false, true, true, "  INPUT  "));
        assert!(visible(TABS[1], false, true, true, "快捷"));
        assert!(visible(TABS[1], false, true, false, "快捷"));
        assert!(!visible(TABS[1], false, true, false, "代理"));
        assert!(visible(TABS[3], false, true, true, "代理"));
        assert!(visible(TABS[2], false, true, true, "提示音"));
    }
    #[test]
    fn machine_visibility() {
        for t in TABS {
            assert_eq!(visible(t, true, true, true, ""), t.id != "devices");
            assert_eq!(visible(t, false, false, true, ""), t.id != "terminal");
        }
    }
    #[test]
    fn field_search_uses_descriptions_and_aliases() {
        let agents = json!([]);
        assert_eq!(
            matching_fields("代理", &agents, false, true)[0].target,
            "grok-proxy-url"
        );
        assert_eq!(
            matching_fields("api key", &agents, false, true)[0].target,
            "auth-secret"
        );
        assert_eq!(
            matching_fields("提示音", &agents, false, true)[0].target,
            "sound"
        );
        assert!(matching_fields("not-a-setting", &agents, false, true).is_empty());
        assert!(
            matching_fields("托盘", &agents, false, true)
                .iter()
                .any(|field| field.target == "close-to-tray")
        );
        assert_eq!(
            matching_fields("收尾", &agents, false, true)[0].target,
            "settings-auto-settle"
        );
    }
    #[test]
    fn field_search_keeps_platform_and_peer_tabs_hidden() {
        let agents = json!([]);
        assert!(
            matching_fields("终端", &agents, false, false)
                .iter()
                .all(|field| field.tab != "terminal")
        );
        assert!(
            matching_fields("手机", &agents, true, true)
                .iter()
                .all(|field| field.tab != "devices")
        );
    }
    #[test]
    fn worktree_and_moved_terminal_settings_search_both_locales() {
        for (query, tab, target) in [
            ("分支目录", "worktrees", "worktree-parent"),
            ("branch folder", "worktrees", "worktree-parent"),
            ("分支名前缀", "worktrees", "worktree-prefix"),
            ("remote tracking base", "worktrees", "worktree-start"),
            ("OpenConsole", "terminal", "conpty-host"),
            ("AI 补全兼容性", "terminal", "completion-hints"),
            ("已归档", "usage", "settings-auto-settle"),
            ("已收尾", "usage", "settings-auto-settle"),
            ("archive", "usage", "settings-auto-settle"),
            ("settle", "usage", "settings-auto-settle"),
            ("supervision observation range", "background", "supervision-minutes"),
        ] {
            assert!(matching_fields(query, &json!([]), false, true)
                .iter().any(|field| field.tab == tab && field.target == target), "{query}");
        }
    }
    #[test]
    fn usage_controls_route_to_the_usage_subpage() {
        let usage = SettingField {
            tab: "usage",
            target: "usage-week".into(),
            agent: None,
            cn: "每周起始日".into(),
            en: "Week starts on".into(),
            description_cn: String::new(),
            description_en: String::new(),
            aliases: String::new(),
        };
        let data = SettingField {
            target: "data-storage".into(),
            ..usage.clone()
        };
        assert!(usage_detail_target(&usage));
        assert!(!usage_detail_target(&data));
    }
}
