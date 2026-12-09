//! The world's land, drawn under the map's markers so places read as places
//! when online maps are off, and while tiles load when they are on.
//!
//! The outlines are Natural Earth's 1:110m land polygons (public domain),
//! kept as published in `data/maps/land-110m.geojson`.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::map::project;

const GEOJSON: &str = include_str!("../../../data/maps/land-110m.geojson");

#[derive(Deserialize)]
struct Collection {
    features: Vec<Feature>,
}

#[derive(Deserialize)]
struct Feature {
    geometry: Geometry,
}

/// Rings of `[longitude, latitude]`; the first ring of a polygon is its
/// outline, any others its holes.
#[derive(Deserialize)]
#[serde(tag = "type", content = "coordinates")]
enum Geometry {
    Polygon(Vec<Vec<[f64; 2]>>),
    MultiPolygon(Vec<Vec<Vec<[f64; 2]>>>),
}

/// One piece of land in world coordinates, with the box around it.
#[derive(Debug)]
pub struct Outline {
    pub points: Vec<(f64, f64)>,
    pub min: (f64, f64),
    pub max: (f64, f64),
}

/// Every piece of land, read once.
pub fn outlines() -> &'static [Outline] {
    static LAND: OnceLock<Vec<Outline>> = OnceLock::new();
    LAND.get_or_init(|| {
        let Ok(collection) = serde_json::from_str::<Collection>(GEOJSON) else {
            return Vec::new();
        };
        collection
            .features
            .into_iter()
            .flat_map(|feature| match feature.geometry {
                Geometry::Polygon(rings) => vec![rings],
                Geometry::MultiPolygon(polygons) => polygons,
            })
            .filter_map(|rings| rings.into_iter().next())
            .map(|ring| {
                let points: Vec<(f64, f64)> = ring
                    .iter()
                    .map(|&[longitude, latitude]| project(latitude, longitude))
                    .collect();
                let min = points.iter().fold((f64::MAX, f64::MAX), |(x, y), point| {
                    (x.min(point.0), y.min(point.1))
                });
                let max = points.iter().fold((f64::MIN, f64::MIN), |(x, y), point| {
                    (x.max(point.0), y.max(point.1))
                });
                Outline { points, min, max }
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_land_reads_and_lies_on_the_map() {
        let land = outlines();
        assert!(land.len() > 100, "{}", land.len());
        for outline in land {
            assert!(outline.points.len() >= 3);
            assert!(outline.min.0 >= 0.0 && outline.max.0 <= 1.0);
            assert!(outline.min.1 >= 0.0 && outline.max.1 <= 1.0);
        }
    }
}
