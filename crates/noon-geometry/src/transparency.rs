//! Camera-independent binary space partition for exact back-to-front triangle blending.
//! Clipping retains barycentric coordinates in the input triangle, so all vertex attributes
//! follow the same split. Moving the eye only changes traversal order.
use noon_core::{SemanticCamera3D, SemanticProjection3D, SemanticVec3};
use std::ops::Range;

type Point = [f64; 3];

#[derive(Clone, Copy)]
struct Corner {
    point: Point,
    weight: Point,
}

#[derive(Clone)]
struct Polygon {
    primitive: usize,
    corners: Vec<Corner>,
    plane: Plane,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Plane {
    point: Point,
    normal: Point,
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn mix(a: Point, b: Point, t: f64) -> Point {
    std::array::from_fn(|i| a[i] * (1. - t) + b[i] * t)
}

impl Plane {
    fn triangle([a, b, c]: [Point; 3]) -> Option<Self> {
        let p = sub(b, a);
        let q = sub(c, a);
        let n = [
            p[1] * q[2] - p[2] * q[1],
            p[2] * q[0] - p[0] * q[2],
            p[0] * q[1] - p[1] * q[0],
        ];
        let length = n[0].hypot(n[1]).hypot(n[2]);
        (length > 0. && length.is_finite()).then(|| Self {
            point: a,
            normal: n.map(|x| x / length),
        })
    }

    fn distance(self, p: Point) -> f64 {
        let diff = sub(p, self.point);
        let d = dot(diff, self.normal);
        // Bound roundoff in the dot product relative to the coordinates being subtracted.
        let error: f64 = (0..3)
            .map(|i| (p[i].abs() + self.point[i].abs()) * self.normal[i].abs())
            .sum();
        if d.abs() <= 8. * f64::EPSILON * error {
            0.
        } else {
            d
        }
    }

    fn sides(self, p: &Polygon) -> (bool, bool) {
        if self == p.plane {
            return (false, false);
        }
        let mut negative = false;
        let mut positive = false;
        for c in &p.corners {
            let d = self.distance(c.point);
            negative |= d < 0.;
            positive |= d > 0.;
            if negative && positive {
                break;
            }
        }
        (negative, positive)
    }

    fn split(self, p: Polygon, sides: &mut [Vec<Polygon>; 2]) {
        let mut parts: [Vec<Corner>; 2] = Default::default();
        let mut a = *p.corners.last().unwrap();
        let mut da = self.distance(a.point);
        for &b in &p.corners {
            let db = self.distance(b.point);
            if (da < 0. && db > 0.) || (da > 0. && db < 0.) {
                let t = da / (da - db);
                let cut = Corner {
                    point: mix(a.point, b.point, t),
                    weight: mix(a.weight, b.weight, t),
                };
                for side in &mut parts {
                    side.push(cut)
                }
            }
            if db <= 0. {
                parts[0].push(b)
            }
            if db >= 0. {
                parts[1].push(b)
            }
            a = b;
            da = db;
        }
        for (list, corners) in sides.iter_mut().zip(parts) {
            if corners.len() >= 3 {
                list.push(Polygon { corners, ..p });
            }
        }
    }
}

#[derive(Debug)]
struct Node {
    plane: Plane,
    coplanar: Range<usize>,
    children: [Option<usize>; 2],
}

#[derive(Debug)]
pub struct TrianglePiece {
    pub primitive: usize,
    /// Absent for the uncut input triangle. Clipped convex polygons are in winding order.
    pub weights: Option<Box<[Point]>>,
}

#[derive(Debug, Default)]
pub struct TrianglePartition {
    nodes: Vec<Node>,
    pieces: Vec<TrianglePiece>,
}

impl TrianglePartition {
    /// Input order is the painter tie-breaker for coplanar polygons.
    pub fn new(triangles: &[[Point; 3]], max_pieces: usize) -> Option<Self> {
        if triangles.len() > max_pieces {
            return None;
        }
        let polygons: Vec<_> = triangles
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(primitive, points)| {
                Some(Polygon {
                    primitive,
                    plane: Plane::triangle(points)?,
                    corners: points
                        .into_iter()
                        .enumerate()
                        .map(|(i, point)| {
                            let mut weight = [0.; 3];
                            weight[i] = 1.;
                            Corner { point, weight }
                        })
                        .collect(),
                })
            })
            .collect();
        let mut tree = Self::default();
        if polygons.is_empty() {
            return Some(tree);
        }
        let mut piece_count = polygons.len();
        let mut pending = vec![(None::<(usize, usize)>, polygons)];
        while let Some((parent, polygons)) = pending.pop() {
            let splitter = choose_plane(&polygons);
            let index = tree.nodes.len();
            if let Some((parent, side)) = parent {
                tree.nodes[parent].children[side] = Some(index);
            }
            let start = tree.pieces.len();
            let mut sides: [Vec<Polygon>; 2] = Default::default();
            for poly in polygons {
                match splitter.sides(&poly) {
                    (true, true) => {
                        if piece_count == max_pieces {
                            return None;
                        }
                        piece_count += 1;
                        splitter.split(poly, &mut sides)
                    }
                    (true, false) => sides[0].push(poly),
                    (false, true) => sides[1].push(poly),
                    (false, false) => {
                        let whole = poly.corners.len() == 3
                            && poly
                                .corners
                                .iter()
                                .enumerate()
                                .all(|(i, c)| c.weight[i] == 1.);
                        let weights =
                            (!whole).then(|| poly.corners.into_iter().map(|c| c.weight).collect());
                        tree.pieces.push(TrianglePiece {
                            primitive: poly.primitive,
                            weights,
                        });
                    }
                }
            }
            tree.nodes.push(Node {
                plane: splitter,
                coplanar: start..tree.pieces.len(),
                children: [None; 2],
            });
            for (side, subset) in sides.into_iter().enumerate() {
                if !subset.is_empty() {
                    pending.push((Some((index, side)), subset));
                }
            }
        }
        Some(tree)
    }

    pub fn pieces(&self) -> &[TrianglePiece] {
        &self.pieces
    }

    /// Fill an existing order buffer. No clipping or triangulation occurs here.
    pub fn back_to_front(&self, camera: SemanticCamera3D, output: &mut Vec<usize>) {
        output.clear();
        if self.nodes.is_empty() {
            return;
        }
        let direction = camera
            .orientation
            .rotate_vector(SemanticVec3::new(0., 0., 1.))
            .unwrap();
        let mut work = vec![(0, false)];
        while let Some((i, visit)) = work.pop() {
            let node = &self.nodes[i];
            if visit {
                output.extend(node.coplanar.clone());
                continue;
            }
            let sign = match camera.projection {
                SemanticProjection3D::Perspective { .. } => {
                    node.plane
                        .distance([camera.position.x, camera.position.y, camera.position.z])
                }
                SemanticProjection3D::Orthographic { .. } => {
                    dot(node.plane.normal, [direction.x, direction.y, direction.z])
                }
            };
            let near = usize::from(sign >= 0.);
            if let Some(child) = node.children[near] {
                work.push((child, false));
            }
            work.push((i, true));
            if let Some(child) = node.children[1 - near] {
                work.push((child, false));
            }
        }
    }
}

fn choose_plane(polygons: &[Polygon]) -> Plane {
    let stride = (polygons.len() / 16).max(1);
    let score = |plane: Plane| {
        let mut counts = [0usize; 2];
        let mut splits = 0;
        for p in polygons.iter().step_by(stride) {
            let (n, f) = plane.sides(p);
            counts[0] += usize::from(n);
            counts[1] += usize::from(f);
            splits += usize::from(n && f);
        }
        counts[0].max(counts[1]) + splits * 2
    };
    let face = polygons
        .iter()
        .step_by((polygons.len() / 8).max(1))
        .min_by_key(|p| score(p.plane))
        .unwrap()
        .plane;
    if polygons.len() < 32 {
        return face;
    }
    // A convex shell has all other triangles on one side of every face. A median
    // spatial partition avoids a linear-height tree for densely sampled surfaces.
    let centers: Vec<Point> = polygons
        .iter()
        .step_by(stride)
        .map(|p| {
            std::array::from_fn(|i| {
                p.corners
                    .iter()
                    .map(|c| c.point[i] / p.corners.len() as f64)
                    .sum()
            })
        })
        .collect();
    let mut best = face;
    let mut cost = score(face);
    for axis in 0..3 {
        let mut coordinates: Vec<_> = centers.iter().map(|p| p[axis]).collect();
        coordinates.sort_unstable_by(f64::total_cmp);
        let mut point = [0.; 3];
        point[axis] = coordinates[coordinates.len() / 2];
        let mut normal = [0.; 3];
        normal[axis] = 1.;
        let plane = Plane { point, normal };
        let candidate = score(plane);
        if candidate < cost
            && coordinates[0] < point[axis]
            && point[axis] < *coordinates.last().unwrap()
        {
            best = plane;
            cost = candidate;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::SemanticRotation3D;
    #[test]
    fn intersecting_planes_change_order_per_ray_and_preserve_coplanar_ties() {
        let triangles = [(1., 0.), (0., 1.), (-1., -1.), (0., 1.)].map(|(sx, sy)| {
            [[-2., -2.], [3., -2.], [-2., 3.]].map(|[x, y]| [x, y, x * sx + y * sy])
        });
        assert!(TrianglePartition::new(&triangles, triangles.len()).is_none());
        let tree = TrianglePartition::new(&triangles, 100).unwrap();
        let mut order = Vec::new();
        for reversed in [false, true] {
            let axis = SemanticVec3::new(0., 1., 0.);
            let eye = if reversed { -10. } else { 10. };
            let camera = SemanticCamera3D::new(
                SemanticVec3::new(0., 0., eye),
                SemanticRotation3D::from_axis_angle(
                    axis,
                    if reversed { std::f64::consts::PI } else { 0. },
                )
                .unwrap(),
                SemanticProjection3D::Orthographic {
                    height: 8.,
                    near: 0.1,
                    far: 30.,
                },
            )
            .unwrap();
            tree.back_to_front(camera, &mut order);
            for [x, y] in [[-0.43, 0.2], [0.3, -0.1], [-0.1, -0.5], [0.29, 0.36]] {
                let mut hits = Vec::new();
                for &index in &order {
                    let piece = &tree.pieces()[index];
                    let triangle = triangles[piece.primitive];
                    let polygon: Vec<_> = match &piece.weights {
                        None => triangle.to_vec(),
                        Some(weights) => weights
                            .iter()
                            .map(|w| {
                                std::array::from_fn(|a| {
                                    w[0] * triangle[0][a]
                                        + w[1] * triangle[1][a]
                                        + w[2] * triangle[2][a]
                                })
                            })
                            .collect(),
                    };
                    if polygon
                        .iter()
                        .zip(polygon.iter().cycle().skip(1))
                        .all(|(a, b)| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]) >= 0.)
                    {
                        hits.push(piece.primitive);
                    }
                }
                let depths: [f64; 4] = [x, y, -x - y, y];
                let mut expected = [0, 1, 2, 3];
                expected.sort_by(|&a, &b| {
                    ((eye - depths[b]).abs()).total_cmp(&(eye - depths[a]).abs())
                });
                assert_eq!(hits, expected, "eye={eye}, ray=({x},{y})");
            }
        }
    }
}
