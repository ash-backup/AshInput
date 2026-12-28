use pinyin_engine::{Engine, KeyEvent};
use std::io::{self, BufRead};

const HELP: &str = "pinyin-engine [nihao :space :script zhongguo 1]
输入普通文本或逐行输入命令，数字 1–9 选词。无参数时从标准输入读取。
:space  :enter  :back  :esc  :lang  :punct  :script  :syllable  :correct  :rare  :symbol=℃  :quit
生僻字示例 :rare \"shui shui shui\" 1";

fn run(engine: &mut Engine, input: &str) -> bool {
    use KeyEvent::*;
    let mut output = String::new();
    let command = match input {
        ":quit" => return false,
        ":space" => Some(Space),
        ":enter" => Some(Enter),
        ":back" => Some(Backspace),
        ":esc" => Some(Escape),
        ":lang" => Some(ToggleLanguage),
        ":punct" => Some(TogglePunctuation),
        ":script" => Some(ToggleScript),
        ":syllable" => Some(ToggleSyllable),
        ":rare" => {
            if !engine.rare_active() && !engine.preedit().raw.is_empty() {
                println!("请先选词，或按 Esc 取消当前输入");
            }
            Some(ToggleRareCharacter)
        }
        ":correct" => {
            let mut settings = engine.settings().clone();
            settings.match_options.correction = !settings.match_options.correction;
            engine.set_settings(settings);
            None
        }
        text => match text.strip_prefix(":symbol=") {
            Some(symbol) => Some(InsertSymbol(symbol.to_owned())),
            None => {
                for c in text.chars() {
                    let result = engine.handle_key(Char(c));
                    if let Some(commit) = result.commit {
                        output.push_str(&commit);
                    } else if !result.handled {
                        output.push(c);
                    }
                }
                None
            }
        },
    };
    if let Some(key) = command {
        output = engine.handle_key(key).commit.unwrap_or_default();
    }
    display(engine, &output);
    true
}

fn display(engine: &Engine, output: &str) {
    if !output.is_empty() {
        println!("上屏 {output}");
    }
    let view = engine.preedit();
    let settings = engine.settings();
    let mode = if engine.rare_active() {
        "生僻字"
    } else if settings.english {
        "英"
    } else {
        "中"
    };
    println!(
        "{mode} {} {} 纠错{} | {}",
        if settings.western_punctuation {
            ".,"
        } else {
            "。，"
        },
        if settings.traditional { "繁" } else { "简" },
        if settings.match_options.correction {
            "开"
        } else {
            "关"
        },
        view.display_text()
    );
    for (i, candidate) in view.candidates.iter().enumerate() {
        println!(
            "{}  {}  [{}]",
            i + 1,
            candidate.text,
            candidate.entry.pinyin
        );
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    if matches!(args.peek().map(String::as_str), Some("--help" | "-h")) {
        println!("{HELP}");
        return Ok(());
    }
    let mut engine = Engine::load_default()?;
    if args.peek().is_none() {
        println!("{HELP}");
        for line in io::stdin().lock().lines() {
            if !run(&mut engine, &line?) {
                break;
            }
        }
    } else {
        for arg in args {
            if !run(&mut engine, &arg) {
                break;
            }
        }
    }
    Ok(())
}
