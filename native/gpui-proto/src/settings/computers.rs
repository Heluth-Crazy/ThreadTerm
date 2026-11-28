use super::*;
impl Dialog {
    pub(super) fn computers_tab(&self) -> Div {
        column().children(self.computers.clone())
    }
}
