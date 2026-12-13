use o3::base::cell;

pub struct Work(pub std::ffi::c_int);

impl cell::raw::Progress for Work {
    fn progress(&self) -> std::ffi::c_int {
        self.0
    }
}

impl cell::raw::Authorize for Work {
    fn decide(&self, action: std::ffi::c_int, args: [cell::raw::Name<'_>; 4]) -> std::ffi::c_int {
        let expected = match action {
            42 => [Some(c"a"), None, Some(c"main"), None],
            43 => [None, Some(c"b"), None, Some(c"origin")],
            _ => return 0,
        };
        if args.map(cell::raw::Name::get) == expected {
            self.0.wrapping_neg()
        } else {
            0
        }
    }
}
