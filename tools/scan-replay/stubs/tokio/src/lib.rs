pub mod sync { pub mod mpsc {
    pub struct UnboundedSender<T>(std::sync::mpsc::Sender<T>);
    pub struct UnboundedReceiver<T>(std::sync::mpsc::Receiver<T>);
    impl<T> UnboundedSender<T> { pub fn send(&self, t: T) -> Result<(), T> { self.0.send(t).map_err(|e| e.0) } }
    impl<T> UnboundedReceiver<T> { pub async fn recv(&mut self) -> Option<T> { self.0.try_recv().ok() } }
    pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) { let (a, b) = std::sync::mpsc::channel(); (UnboundedSender(a), UnboundedReceiver(b)) }
}}
