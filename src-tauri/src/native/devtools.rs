//! One authenticated loopback socket per browser. Never expose a process-wide debugging port.
use super::{ui, VIEWS};
use cef::{rc::Rc, *};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{
    handshake::server::{Request, Response},
    Message,
};

wrap_dev_tools_message_observer! {
    pub struct Observer { tx:mpsc::Sender<Vec<u8>>, }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self,_browser:Option<&mut Browser>,message:Option<&[u8]>)->i32{
            if let Some(bytes)=message{let _=self.tx.try_send(bytes.to_vec());}
            1
        }
    }
}

pub fn serve(
    app: tauri::AppHandle,
    listener: tokio::net::TcpListener,
    token: String,
    id: String,
    browser: &Browser,
) -> Option<(Registration, tauri::async_runtime::JoinHandle<()>)> {
    let (tx, mut rx) = mpsc::channel(256);
    let mut observer = Observer::new(tx);
    let registration = browser
        .host()?
        .add_dev_tools_message_observer(Some(&mut observer))?;
    let task = tauri::async_runtime::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            // Input acknowledgements are tiny. Do not wait for a previous
            // packet's TCP ACK before sending the next CDP response.
            if stream.set_nodelay(true).is_err() {
                continue;
            }
            let handshake =
                tokio_tungstenite::accept_hdr_async(stream, |req: &Request, res: Response| {
                    if req.uri().path() == format!("/{token}") {
                        Ok(res)
                    } else {
                        Err(tauri::http::Response::builder()
                            .status(403)
                            .body(None)
                            .unwrap())
                    }
                });
            let Ok(Ok(mut ws)) =
                tokio::time::timeout(std::time::Duration::from_secs(3), handshake).await
            else {
                continue;
            };
            while rx.try_recv().is_ok() {}
            loop {
                tokio::select! {
                    msg=ws.next()=>{
                        match msg{
                            Some(Ok(Message::Text(text)))=>{
                                let key=id.clone();
                                if ui(&app,move||{
                                    let host=VIEWS.with_borrow(|views|views.get(&key)?.browser.host()).ok_or("Closed")?;
                                    #[cfg(feature="native-bench")]
                                    super::trace::input(&text);
                                    if text.contains("\"Input.") {super::interactive();}
                                    host.send_dev_tools_message(Some(text.as_bytes()));
                                    Ok(())
                                }).await.is_err(){return;}
                            }
                            Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
                            _=>break,
                        }
                    }
                    msg=rx.recv()=>{
                        let Some(bytes)=msg else{return};
                        if let Ok(text)=String::from_utf8(bytes){
                            if ws.send(Message::Text(text.into())).await.is_err(){break;}
                        }
                    }
                }
            }
        }
    });
    Some((registration, task))
}
