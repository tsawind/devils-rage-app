//! Just enough of Tauri for the planet scan to compile in the replay rig.
use std::path::PathBuf;
#[derive(Clone, Default)]
pub struct AppHandle;
pub struct PathResolver;
impl PathResolver {
    pub fn app_local_data_dir(&self) -> Result<PathBuf, String> { Ok(std::env::temp_dir()) }
    pub fn document_dir(&self) -> Result<PathBuf, String> { Ok(std::env::temp_dir()) }
}
pub trait Manager {
    fn path(&self) -> PathResolver { PathResolver }
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> { unimplemented!("replay") }
}
impl Manager for AppHandle {}
pub struct State<'a, T>(&'a T);
impl<'a, T> From<&'a T> for State<'a, T> { fn from(t: &'a T) -> Self { State(t) } }
impl<'a, T> State<'a, T> { pub fn inner(&self) -> &'a T { self.0 } }
impl<'a, T> std::ops::Deref for State<'a, T> { type Target = T; fn deref(&self) -> &T { self.0 } }
pub mod ipc {
    pub struct Response(pub Vec<u8>);
    impl Response { pub fn new(v: Vec<u8>) -> Self { Response(v) } }
}
pub mod async_runtime {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    pub struct JoinHandle<T>(Option<T>);
    impl<T: Unpin> Future for JoinHandle<T> {
        type Output = Result<T, String>;
        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> { Poll::Ready(Ok(self.0.take().unwrap())) }
    }
    pub fn spawn_blocking<T, F: FnOnce() -> T>(f: F) -> JoinHandle<T> { JoinHandle(Some(f())) }
    pub fn spawn<F: Future + Send + 'static>(_f: F) {}
}
