//! The editor's player. The video being cut is not downloaded to be played:
//! the player asks this app for it under an address of the app's own
//! ("rushpreview"), a piece at a time, and each piece is read from the
//! video's site as it is asked for (the engine's clip.rs).

use tauri::http::{header, Request, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// The address the player asks under: `rushpreview://localhost/<stream>`
/// (on Windows, `http://rushpreview.localhost/<stream>`).
pub const SCHEME: &str = "rushpreview";

/// "bytes=100-" or "bytes=100-200": where the piece asked for starts, and
/// where it ends if that is said. No such header: from the start.
fn range(asked: Option<&str>) -> (u64, Option<u64>) {
    let Some((from, to)) = asked.and_then(|a| a.trim().strip_prefix("bytes=")).and_then(|r| r.split(',').next()?.split_once('-')) else {
        return (0, None);
    };
    (from.trim().parse().unwrap_or(0), to.trim().parse().ok())
}

fn refuse(status: StatusCode, why: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(why.as_bytes().to_vec())
        .expect("a plain answer")
}

/// Answers the player with the piece of the stream it asked for.
pub fn serve<R: Runtime>(ctx: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let Some(state) = ctx.app_handle().try_state::<crate::AppState>() else {
        return responder.respond(refuse(StatusCode::SERVICE_UNAVAILABLE, "the app is still starting"));
    };
    let engine = state.0.clone();
    let stream = request.uri().path().trim_matches('/').to_string();
    let (start, end) = range(request.headers().get(header::RANGE).and_then(|v| v.to_str().ok()));
    tauri::async_runtime::spawn(async move {
        let answer = match engine.preview_chunk(&stream, start, end).await {
            Ok(piece) if piece.bytes.is_empty() => refuse(StatusCode::RANGE_NOT_SATISFIABLE, "past the end of the stream"),
            Ok(piece) => {
                let last = piece.start + piece.bytes.len() as u64 - 1;
                let whole = piece.total.map_or("*".to_string(), |total| total.to_string());
                Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, piece.content_type)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_RANGE, format!("bytes {}-{last}/{whole}", piece.start))
                    .header(header::CONTENT_LENGTH, piece.bytes.len())
                    .header(header::CACHE_CONTROL, "no-store")
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .body(piece.bytes)
                    .expect("a piece of the stream")
            }
            Err(why) => {
                tracing::debug!("a piece of a video being cut could not be read: {why}");
                refuse(StatusCode::BAD_GATEWAY, &why)
            }
        };
        responder.respond(answer);
    });
}

#[cfg(test)]
mod tests {
    use super::range;

    #[test]
    fn the_piece_asked_for_is_read_from_the_request() {
        assert_eq!(range(Some("bytes=0-")), (0, None));
        assert_eq!(range(Some("bytes=1048576-2097151")), (1_048_576, Some(2_097_151)));
        assert_eq!(range(Some(" bytes=5-9, 20-30")), (5, Some(9)));
        assert_eq!(range(None), (0, None));
        assert_eq!(range(Some("lines=1-2")), (0, None));
    }
}
