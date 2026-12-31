//! Icons and logos embedded in the binary.

use std::borrow::Cow;

use gpui_kit::assets::{Assets as ComponentAssets, icon_assets};
use gpui_kit::{AssetSource, Result, SharedString};

pub const WORDMARK: &str = "brand/wordmark.svg";
pub const EMBLEM: &str = "brand/emblem.svg";

// Lucide icons used in addition to those the components bring along.
icon_assets!(
    Icons,
    [
        ALargeSmall,
        AppWindow,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        Captions,
        AudioLines,
        Check,
        ChevronDown,
        ChevronRight,
        CirclePlay,
        CircleQuestionMark,
        Copy,
        Cpu,
        Download,
        FileDown,
        FolderOpen,
        Languages,
        GripVertical,
        MessageSquare,
        Mic,
        PanelLeft,
        Pencil,
        Phone,
        Play,
        Plus,
        Radio,
        Search,
        Settings,
        Square,
        Trash,
        TriangleAlert,
        Users,
        Volume2,
        X,
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            WORDMARK => Ok(Some(Cow::Borrowed(include_bytes!(
                "../../assets/wordmark.svg"
            )))),
            EMBLEM => Ok(Some(Cow::Borrowed(include_bytes!(
                "../../assets/emblem.svg"
            )))),
            _ => match Icons.load(path)? {
                Some(icon) => Ok(Some(icon)),
                None => ComponentAssets.load(path),
            },
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = ComponentAssets.list(path)?;
        paths.extend(Icons.list(path)?);
        paths.extend(
            [WORDMARK, EMBLEM]
                .into_iter()
                .filter(|brand| brand.starts_with(path))
                .map(SharedString::from),
        );
        Ok(paths)
    }
}
