//! Annotation scales (`SCALE`) and page setups (`PLOTSETTINGS`).
//!
//! A page setup's fields are the plot settings a layout begins with, in the same order (the
//! specification gives them in its LAYOUT section, each marked as a plot setting; a layout reads
//! them through [`plot_settings`] too). A page setup's handles after the common ones aren't
//! given by the specification for the object itself: they are kept whole
//! ([`PageSetup::handles`]).
//!
//! From the specification's sections on the SCALE and LAYOUT objects, as facts; our own code.

use crate::frame::{object_common, Obj, ObjCommon};
use crate::mutant;
use crate::raw::{take, RawBits};
use crate::DwgError;

/// An annotation scale: paper units to drawing units.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Scale {
    pub common: ObjCommon,
    /// DXF `70`, which the specification leaves unnamed.
    pub flag: u16,
    pub name: String,
    /// Paper units (DXF `140`).
    pub paper: f64,
    /// Drawing units (DXF `141`).
    pub drawing: f64,
    /// Whether it is a unit scale (DXF `290`).
    pub unit: bool,
}

/// Reads an annotation scale.
pub fn scale(o: &mut Obj<'_>) -> Result<Scale, DwgError> {
    let common = object_common(o)?;
    let flag = o.d.bs()?;
    let name = o.tv()?;
    let (a, b) = (o.d.bd()?, o.d.bd()?);
    let (paper, drawing) = if mutant::active("ScaleUnitsSwapped") {
        (b, a)
    } else {
        (a, b)
    };
    let unit = o.d.b()?;
    o.finish()?;
    Ok(Scale {
        common,
        flag,
        name,
        paper,
        drawing,
        unit,
    })
}

/// The plot settings: a page setup's fields, and the ones a layout begins with.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PlotSettings {
    /// The page setup's name (DXF `1`).
    pub name: String,
    /// The printer or its configuration file (DXF `2`).
    pub printer: String,
    /// DXF `70`.
    pub flags: u16,
    /// Left, bottom, right and top, in millimetres.
    pub margins: [f64; 4],
    /// Width and height, in millimetres.
    pub paper: [f64; 2],
    /// DXF `4`.
    pub paper_size: String,
    pub origin: [f64; 2],
    /// DXF `72`.
    pub paper_units: u16,
    /// DXF `73`.
    pub rotation: u16,
    /// DXF `74`.
    pub plot_type: u16,
    pub window_min: [f64; 2],
    pub window_max: [f64; 2],
    /// The custom scale: real-world units over drawing units.
    pub scale_units: [f64; 2],
    /// DXF `7`.
    pub style_sheet: String,
    /// DXF `75`.
    pub scale_type: u16,
    /// DXF `147`.
    pub scale_factor: f64,
    pub image_origin: [f64; 2],
    /// Shade plot mode, resolution level and custom DPI (DXF `76`, `77`, `78`).
    pub shade: [u16; 3],
}

/// Reads the plot settings from the data (or string) stream.
pub fn plot_settings(o: &mut Obj<'_>) -> Result<PlotSettings, DwgError> {
    let name = o.tv()?;
    let printer = o.tv()?;
    let flags = o.d.bs()?;
    let margins = [o.d.bd()?, o.d.bd()?, o.d.bd()?, o.d.bd()?];
    let paper = o.d.bd2()?;
    let paper_size = o.tv()?;
    let origin = o.d.bd2()?;
    let paper_units = o.d.bs()?;
    let rotation = o.d.bs()?;
    let plot_type = o.d.bs()?;
    let window_min = o.d.bd2()?;
    let window_max = o.d.bd2()?;
    let scale_units = [o.d.bd()?, o.d.bd()?];
    let style_sheet = o.tv()?;
    let scale_type = o.d.bs()?;
    let scale_factor = o.d.bd()?;
    let image_origin = o.d.bd2()?;
    let shade = if mutant::active("PlotShadeSkipped") {
        [0; 3]
    } else {
        [o.d.bs()?, o.d.bs()?, o.d.bs()?]
    };
    Ok(PlotSettings {
        name,
        printer,
        flags,
        margins,
        paper,
        paper_size,
        origin,
        paper_units,
        rotation,
        plot_type,
        window_min,
        window_max,
        scale_units,
        style_sheet,
        scale_type,
        scale_factor,
        image_origin,
        shade,
    })
}

/// A page setup: its plot settings, and its handles after the common ones, kept whole.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PageSetup {
    pub common: ObjCommon,
    pub settings: PlotSettings,
    /// The handle stream after the common handles, its padding included.
    pub handles: RawBits,
}

/// Reads a page setup (`PLOTSETTINGS`).
pub fn page_setup(o: &mut Obj<'_>) -> Result<PageSetup, DwgError> {
    let common = object_common(o)?;
    let settings = plot_settings(o)?;
    o.finish()?;
    let k = o.hs.left();
    let handles = take(&mut o.hs, k)?;
    Ok(PageSetup {
        common,
        settings,
        handles,
    })
}
