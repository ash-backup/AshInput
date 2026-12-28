use std::ffi::OsString;
use std::io;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Route {
    #[default]
    Settings,
    AccountPicker,
    Pending,
}

impl Route {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Self> {
        let mut args = args.into_iter();
        let route = match args.next() {
            None => Self::Settings,
            Some(arg) if arg == "--account-picker" => Self::AccountPicker,
            Some(arg) if arg == "--page=pending" => Self::Pending,
            Some(arg) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("无法识别设置启动参数：{}", arg.to_string_lossy()),
                ))
            }
        };
        if args.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "每次只能指定一个设置入口。",
            ));
        }
        Ok(route)
    }

    pub fn ui(self, needs_setup: bool) -> (&'static str, &'static str) {
        match self {
            Self::AccountPicker if !needs_setup => ("account-picker", ""),
            Self::Pending => ("settings", "pending"),
            _ => ("settings", ""),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Route;

    #[test]
    fn command_line_routes_and_first_run_precedence() {
        let parse = |args: &[&str]| Route::parse(args.iter().map(|arg| (*arg).into()));
        assert_eq!(parse(&[]).unwrap().ui(false), ("settings", ""));
        assert_eq!(
            parse(&["--account-picker"]).unwrap().ui(false),
            ("account-picker", "")
        );
        assert_eq!(
            parse(&["--account-picker"]).unwrap().ui(true),
            ("settings", "")
        );
        for needs_setup in [false, true] {
            assert_eq!(
                parse(&["--page=pending"]).unwrap().ui(needs_setup),
                ("settings", "pending")
            );
        }
        assert!(parse(&["--page=words"]).is_err());
        assert!(parse(&["--account-picker", "--page=pending"]).is_err());
    }
}
