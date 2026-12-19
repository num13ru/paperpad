use std::fmt;

use crate::framebuffer::PresentationBuffer;

pub const LETTERBOX_RGB: u32 = 0x0080_8080;
pub const PAN_STEP_SOURCE_PIXELS: i32 = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FitRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoomLevel {
    X1,
    X2,
    X4,
}

impl ZoomLevel {
    pub const fn factor(self) -> u32 {
        match self {
            Self::X1 => 1,
            Self::X2 => 2,
            Self::X4 => 4,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::X1 => "1x",
            Self::X2 => "2x",
            Self::X4 => "4x",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PanOffset {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ViewMode {
    #[default]
    Fit,
    Zoom(ZoomLevel),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ViewportState {
    mode: ViewMode,
    pan: PanOffset,
}

impl ViewportState {
    pub fn mode(self) -> ViewMode {
        self.mode
    }

    pub fn pan(self) -> PanOffset {
        self.pan
    }

    pub fn select(
        &mut self,
        mode: ViewMode,
        source_width: u32,
        source_height: u32,
        target_width: u32,
        target_height: u32,
    ) -> bool {
        let previous = *self;
        self.mode = mode;
        self.pan = centered_pan(
            mode,
            source_width,
            source_height,
            target_width,
            target_height,
        );
        *self != previous
    }

    pub fn center(
        &mut self,
        source_width: u32,
        source_height: u32,
        target_width: u32,
        target_height: u32,
    ) -> bool {
        let pan = centered_pan(
            self.mode,
            source_width,
            source_height,
            target_width,
            target_height,
        );
        let changed = self.pan != pan;
        self.pan = pan;
        changed
    }

    pub fn clamp(
        &mut self,
        source_width: u32,
        source_height: u32,
        target_width: u32,
        target_height: u32,
    ) -> bool {
        let pan = clamp_pan(
            self.mode,
            self.pan,
            source_width,
            source_height,
            target_width,
            target_height,
        );
        let changed = self.pan != pan;
        self.pan = pan;
        changed
    }

    pub fn pan_by(
        &mut self,
        delta_x: i32,
        delta_y: i32,
        source_width: u32,
        source_height: u32,
        target_width: u32,
        target_height: u32,
    ) -> bool {
        let ViewMode::Zoom(zoom) = self.mode else {
            return false;
        };
        let maximum = maximum_pan(
            zoom,
            source_width,
            source_height,
            target_width,
            target_height,
        );
        let pan = PanOffset {
            x: add_signed_clamped(self.pan.x, delta_x, maximum.x),
            y: add_signed_clamped(self.pan.y, delta_y, maximum.y),
        };
        let changed = self.pan != pan;
        self.pan = pan;
        changed
    }

    pub fn label(self) -> String {
        match self.mode {
            ViewMode::Fit => "fit".to_string(),
            ViewMode::Zoom(zoom) => {
                format!("{} pan {},{}", zoom.label(), self.pan.x, self.pan.y)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZoomRect {
    pub target_x: u32,
    pub target_y: u32,
    pub width: u32,
    pub height: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub zoom: ZoomLevel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourcePoint {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RenderError {
    TargetSizeOverflow { width: u32, height: u32 },
    BufferLength { expected: usize, actual: usize },
}

impl fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetSizeOverflow { width, height } => {
                write!(
                    formatter,
                    "target pixel count overflows usize for {width}x{height}"
                )
            }
            Self::BufferLength { expected, actual } => write!(
                formatter,
                "target buffer length mismatch: expected {expected} pixels, got {actual}"
            ),
        }
    }
}

impl std::error::Error for RenderError {}

pub fn fit_rect(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> Option<FitRect> {
    if source_width == 0 || source_height == 0 || target_width == 0 || target_height == 0 {
        return None;
    }

    let (width, height) = if u64::from(target_width) * u64::from(source_height)
        <= u64::from(target_height) * u64::from(source_width)
    {
        let height =
            (u64::from(source_height) * u64::from(target_width) / u64::from(source_width)) as u32;
        (target_width, height.max(1))
    } else {
        let width =
            (u64::from(source_width) * u64::from(target_height) / u64::from(source_height)) as u32;
        (width.max(1), target_height)
    };
    Some(FitRect {
        x: (target_width - width) / 2,
        y: (target_height - height) / 2,
        width,
        height,
    })
}

pub fn maximum_pan(
    zoom: ZoomLevel,
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> PanOffset {
    PanOffset {
        x: maximum_pan_axis(source_width, target_width, zoom.factor()),
        y: maximum_pan_axis(source_height, target_height, zoom.factor()),
    }
}

pub fn centered_pan(
    mode: ViewMode,
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> PanOffset {
    let ViewMode::Zoom(zoom) = mode else {
        return PanOffset::default();
    };
    let maximum = maximum_pan(
        zoom,
        source_width,
        source_height,
        target_width,
        target_height,
    );
    PanOffset {
        x: maximum.x / 2,
        y: maximum.y / 2,
    }
}

pub fn zoom_rect(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
    zoom: ZoomLevel,
    pan: PanOffset,
) -> Option<ZoomRect> {
    if source_width == 0 || source_height == 0 || target_width == 0 || target_height == 0 {
        return None;
    }
    let (target_x, width, source_x) = zoom_axis(source_width, target_width, zoom, pan.x);
    let (target_y, height, source_y) = zoom_axis(source_height, target_height, zoom, pan.y);
    Some(ZoomRect {
        target_x,
        target_y,
        width,
        height,
        source_x,
        source_y,
        zoom,
    })
}

pub fn map_target_to_source(
    state: ViewportState,
    source_width: u16,
    source_height: u16,
    target_width: u32,
    target_height: u32,
    target_x: f64,
    target_y: f64,
) -> Option<SourcePoint> {
    let target_x = target_pixel(target_x, target_width)?;
    let target_y = target_pixel(target_y, target_height)?;
    let source_width_u32 = u32::from(source_width);
    let source_height_u32 = u32::from(source_height);

    let (source_x, source_y) = match state.mode() {
        ViewMode::Fit => map_fit(
            source_width_u32,
            source_height_u32,
            target_width,
            target_height,
            target_x,
            target_y,
        )?,
        ViewMode::Zoom(zoom) => {
            let rect = zoom_rect(
                source_width_u32,
                source_height_u32,
                target_width,
                target_height,
                zoom,
                state.pan(),
            )?;
            let relative_x = target_x
                .checked_sub(rect.target_x)
                .filter(|x| *x < rect.width)?;
            let relative_y = target_y
                .checked_sub(rect.target_y)
                .filter(|y| *y < rect.height)?;
            (
                rect.source_x + relative_x / zoom.factor(),
                rect.source_y + relative_y / zoom.factor(),
            )
        }
    };

    Some(SourcePoint {
        x: u16::try_from(source_x).ok()?,
        y: u16::try_from(source_y).ok()?,
    })
}

fn map_fit(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
    target_x: u32,
    target_y: u32,
) -> Option<(u32, u32)> {
    let rect = fit_rect(source_width, source_height, target_width, target_height)?;
    let relative_x = target_x.checked_sub(rect.x).filter(|x| *x < rect.width)?;
    let relative_y = target_y.checked_sub(rect.y).filter(|y| *y < rect.height)?;
    Some((
        u32::try_from(u64::from(relative_x) * u64::from(source_width) / u64::from(rect.width))
            .ok()?,
        u32::try_from(u64::from(relative_y) * u64::from(source_height) / u64::from(rect.height))
            .ok()?,
    ))
}

pub fn render_view(
    state: ViewportState,
    source: &PresentationBuffer,
    target_width: u32,
    target_height: u32,
    target: &mut [u32],
) -> Result<(), RenderError> {
    match state.mode() {
        ViewMode::Fit => render_fit(source, target_width, target_height, target).map(drop),
        ViewMode::Zoom(zoom) => render_zoom(
            source,
            target_width,
            target_height,
            zoom,
            state.pan(),
            target,
        )
        .map(drop),
    }
}

pub fn render_fit(
    source: &PresentationBuffer,
    target_width: u32,
    target_height: u32,
    target: &mut [u32],
) -> Result<Option<FitRect>, RenderError> {
    validate_target(target_width, target_height, target.len())?;
    target.fill(LETTERBOX_RGB);
    let Some(rect) = fit_rect(
        u32::from(source.width()),
        u32::from(source.height()),
        target_width,
        target_height,
    ) else {
        return Ok(None);
    };

    let source_width = usize::from(source.width());
    for target_y in 0..rect.height {
        let source_y =
            (u64::from(target_y) * u64::from(source.height()) / u64::from(rect.height)) as usize;
        let target_row = usize::try_from(rect.y + target_y).expect("target row fits usize")
            * usize::try_from(target_width).expect("target width fits usize");
        for target_x in 0..rect.width {
            let source_x =
                (u64::from(target_x) * u64::from(source.width()) / u64::from(rect.width)) as usize;
            let target_index =
                target_row + usize::try_from(rect.x + target_x).expect("target column fits usize");
            target[target_index] = source.pixels()[source_y * source_width + source_x];
        }
    }
    Ok(Some(rect))
}

pub fn render_zoom(
    source: &PresentationBuffer,
    target_width: u32,
    target_height: u32,
    zoom: ZoomLevel,
    pan: PanOffset,
    target: &mut [u32],
) -> Result<Option<ZoomRect>, RenderError> {
    validate_target(target_width, target_height, target.len())?;
    target.fill(LETTERBOX_RGB);
    let Some(rect) = zoom_rect(
        u32::from(source.width()),
        u32::from(source.height()),
        target_width,
        target_height,
        zoom,
        pan,
    ) else {
        return Ok(None);
    };

    let source_width = usize::from(source.width());
    let zoom = rect.zoom.factor();
    for target_y in 0..rect.height {
        let source_y =
            usize::try_from(rect.source_y + target_y / zoom).expect("source row fits usize");
        let target_row = usize::try_from(rect.target_y + target_y).expect("target row fits usize")
            * usize::try_from(target_width).expect("target width fits usize");
        for target_x in 0..rect.width {
            let source_x =
                usize::try_from(rect.source_x + target_x / zoom).expect("source column fits usize");
            let target_index = target_row
                + usize::try_from(rect.target_x + target_x).expect("target column fits usize");
            target[target_index] = source.pixels()[source_y * source_width + source_x];
        }
    }
    Ok(Some(rect))
}

fn validate_target(
    target_width: u32,
    target_height: u32,
    actual: usize,
) -> Result<(), RenderError> {
    let expected =
        usize::try_from(u64::from(target_width) * u64::from(target_height)).map_err(|_| {
            RenderError::TargetSizeOverflow {
                width: target_width,
                height: target_height,
            }
        })?;
    if actual != expected {
        return Err(RenderError::BufferLength { expected, actual });
    }
    Ok(())
}

fn target_pixel(value: f64, extent: u32) -> Option<u32> {
    if !value.is_finite() || value < 0.0 || value >= f64::from(extent) {
        return None;
    }
    Some(value.floor() as u32)
}

fn maximum_pan_axis(source: u32, target: u32, zoom: u32) -> u32 {
    if source == 0 || target == 0 {
        return 0;
    }
    let visible_source_pixels = target.div_ceil(zoom);
    source.saturating_sub(visible_source_pixels)
}

fn clamp_pan(
    mode: ViewMode,
    pan: PanOffset,
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> PanOffset {
    let ViewMode::Zoom(zoom) = mode else {
        return PanOffset::default();
    };
    let maximum = maximum_pan(
        zoom,
        source_width,
        source_height,
        target_width,
        target_height,
    );
    PanOffset {
        x: pan.x.min(maximum.x),
        y: pan.y.min(maximum.y),
    }
}

fn add_signed_clamped(value: u32, delta: i32, maximum: u32) -> u32 {
    if delta.is_negative() {
        value.saturating_sub(delta.unsigned_abs())
    } else {
        value.saturating_add(delta as u32).min(maximum)
    }
}

fn zoom_axis(source: u32, target: u32, zoom: ZoomLevel, pan: u32) -> (u32, u32, u32) {
    let scaled = u64::from(source) * u64::from(zoom.factor());
    if scaled <= u64::from(target) {
        let scaled = scaled as u32;
        ((target - scaled) / 2, scaled, 0)
    } else {
        (
            0,
            target,
            pan.min(maximum_pan_axis(source, target, zoom.factor())),
        )
    }
}

#[cfg(test)]
mod tests;
