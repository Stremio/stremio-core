use crate::model::deep_links_ext::DeepLinksExt;
use stremio_core::deep_links::DownloadDeepLinks;

impl DeepLinksExt for DownloadDeepLinks {
    fn into_web_deep_links(self) -> Self {
        Self {
            player: self.player.map(|player| player.replace("stremio://", "#")),
        }
    }
}
