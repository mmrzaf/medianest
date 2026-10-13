//! Deciding which labels a picture has, from picture and phrase vectors.
//!
//! A label starts as its phrases: a linear rule on picture vectors with the
//! model's own scale and bias, shifted so that it fires at
//! [`THRESHOLD_LOGIT`]. Pictures the user marked as showing the label, or
//! not, refine the rule with a small logistic regression held close to the
//! phrases, so a few examples adjust a label without overturning it.
//!
//! The model scores every label on its own, so a picture that clearly shows
//! one thing also scores fairly well for things described alike: a tabby cat
//! for "dog" or "zebra", a motorcycle for "bicycle". Such a label yields to a
//! similar label that fits the picture far better ([`yielding`]).

/// A label applies when the model's logit for a picture and the label's
/// phrases reaches this. SigLIP scores whole captions, so even pictures that
/// clearly show a single named thing have low caption probabilities; this
/// separates them from pictures that do not.
pub const THRESHOLD_LOGIT: f32 = -7.5;

/// How much the other pictures of a moment count towards each picture's
/// probability of a label.
pub const NEIGHBOUR_WEIGHT: f32 = 0.3;

/// Labels whose phrase directions are at least this close are similar: they
/// describe things that look alike, as cat and dog or motorcycle and
/// bicycle do, unlike cat and night.
pub const SIMILAR_LABELS: f32 = 0.85;

/// A label yields to a similar label whose logit for the picture is higher
/// by at least this much. Labels that are both really in a picture, such as
/// a beach and the sea, stay closer than this.
pub const YIELD_MARGIN: f32 = 4.0;

/// Pull of the phrases on a label fitted to examples. Larger keeps the label
/// closer to what its phrases say.
const PRIOR_STRENGTH: f32 = 0.05;
const FIT_STEPS: usize = 300;
const FIT_RATE: f32 = 1.0;

#[must_use]
pub fn sigmoid(logit: f32) -> f32 {
    1.0 / (1.0 + (-logit).exp())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The unit-length mean of vectors, for a label with several phrases.
#[must_use]
pub fn mean_direction(vectors: &[&[f32]]) -> Vec<f32> {
    let Some(first) = vectors.first() else {
        return Vec::new();
    };
    let mut sum = vec![0.0f32; first.len()];
    for vector in vectors {
        for (total, value) in sum.iter_mut().zip(vector.iter()) {
            *total += value;
        }
    }
    let length = dot(&sum, &sum).sqrt();
    if length > 0.0 {
        sum.iter_mut().for_each(|value| *value /= length);
    }
    sum
}

/// A linear rule: a picture vector has the label when `weights · v + bias`
/// is positive.
#[derive(Clone, Debug, PartialEq)]
pub struct Classifier {
    pub weights: Vec<f32>,
    pub bias: f32,
}

impl Classifier {
    /// The rule a label's phrase vector gives with the model's logit scale
    /// and bias.
    #[must_use]
    pub fn from_phrases(phrases: &[f32], scale: f32, bias: f32) -> Self {
        Self {
            weights: phrases.iter().map(|value| value * scale).collect(),
            bias: bias - THRESHOLD_LOGIT,
        }
    }

    #[must_use]
    pub fn logit(&self, picture: &[f32]) -> f32 {
        dot(&self.weights, picture) + self.bias
    }

    #[must_use]
    pub fn probability(&self, picture: &[f32]) -> f32 {
        sigmoid(self.logit(picture))
    }

    /// The rule refined by examples: pictures that show the label (`true`)
    /// and pictures that do not (`false`).
    #[must_use]
    pub fn fitted(&self, examples: &[(&[f32], bool)]) -> Self {
        if examples.is_empty() {
            return self.clone();
        }
        #[allow(clippy::cast_precision_loss)]
        let count = examples.len() as f32;
        let mut fitted = self.clone();
        let mut gradient = vec![0.0f32; self.weights.len()];
        for _ in 0..FIT_STEPS {
            gradient.iter_mut().for_each(|value| *value = 0.0);
            let mut bias_gradient = 0.0f32;
            for (picture, shows) in examples {
                let error = fitted.probability(picture) - if *shows { 1.0 } else { 0.0 };
                for (total, value) in gradient.iter_mut().zip(picture.iter()) {
                    *total += error * value;
                }
                bias_gradient += error;
            }
            for ((weight, total), prior) in
                fitted.weights.iter_mut().zip(&gradient).zip(&self.weights)
            {
                let pull = PRIOR_STRENGTH * (*weight - prior);
                *weight -= FIT_RATE * (total / count + pull);
            }
            let pull = PRIOR_STRENGTH * (fitted.bias - self.bias);
            fitted.bias -= FIT_RATE * (bias_gradient / count + pull);
        }
        fitted
    }
}

/// Which labels are similar to which, from their phrase directions:
/// `similar[a][b]` for distinct labels `a` and `b`.
#[must_use]
pub fn similar_labels(directions: &[Vec<f32>]) -> Vec<Vec<bool>> {
    directions
        .iter()
        .enumerate()
        .map(|(a, first)| {
            directions
                .iter()
                .enumerate()
                .map(|(b, second)| a != b && dot(first, second) >= SIMILAR_LABELS)
                .collect()
        })
        .collect()
}

/// Which labels of one picture yield to a similar label, given the logits of
/// every label for the picture. A label in `kept` never yields.
#[must_use]
pub fn yielding(logits: &[f32], similar: &[Vec<bool>], kept: &[bool]) -> Vec<bool> {
    logits
        .iter()
        .enumerate()
        .map(|(label, own)| {
            !kept.get(label).copied().unwrap_or(false)
                && similar.get(label).is_some_and(|others| {
                    others
                        .iter()
                        .zip(logits)
                        .any(|(alike, other)| *alike && other - own >= YIELD_MARGIN)
                })
        })
        .collect()
}

/// Blends each picture's probability of a label with the mean of the other
/// pictures of the same moment, so a label seen across a moment survives one
/// unclear picture and a lone false match fades.
#[must_use]
pub fn smooth(probabilities: &[f32]) -> Vec<f32> {
    if probabilities.len() < 2 {
        return probabilities.to_vec();
    }
    let total: f32 = probabilities.iter().sum();
    #[allow(clippy::cast_precision_loss)]
    let others = (probabilities.len() - 1) as f32;
    probabilities
        .iter()
        .map(|own| (1.0 - NEIGHBOUR_WEIGHT) * own + NEIGHBOUR_WEIGHT * (total - own) / others)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(values: &[f32]) -> Vec<f32> {
        mean_direction(&[values])
    }

    #[test]
    fn phrases_average_into_a_direction() {
        let mean = mean_direction(&[&[1.0, 0.0], &[0.0, 1.0]]);
        assert!((mean[0] - mean[1]).abs() < 1e-6);
        assert!((dot(&mean, &mean) - 1.0).abs() < 1e-6);
        assert!(mean_direction(&[]).is_empty());
    }

    #[test]
    fn labels_fire_at_the_threshold() {
        let phrase = unit(&[1.0, 0.0, 0.0]);
        let label = Classifier::from_phrases(&phrase, 100.0, -12.0);
        // Model logit of a picture = 100 · cos − 12; the threshold is −7.5.
        let at = |cos: f32| label.probability(&[cos, (1.0 - cos * cos).sqrt(), 0.0]);
        assert!((at(0.045) - 0.5).abs() < 1e-3);
        assert!(at(0.10) > 0.99);
        assert!(at(-0.05) < 0.01);
    }

    #[test]
    fn examples_move_a_label_without_overturning_it() {
        let label = Classifier::from_phrases(&unit(&[1.0, 0.0, 0.0]), 100.0, -12.0);
        let missed = unit(&[0.03, 1.0, 0.0]);
        let wrong = unit(&[0.08, 0.0, 1.0]);
        assert!(label.probability(&missed) < 0.5);
        assert!(label.probability(&wrong) > 0.5);
        let fitted = label.fitted(&[(&missed, true), (&wrong, false)]);
        assert!(
            fitted.probability(&missed) > 0.5,
            "the missed picture now shows it"
        );
        assert!(fitted.probability(&wrong) < 0.5, "the wrong match is gone");
        // A clear match from the phrases stays a match.
        let clear = unit(&[0.15, 0.0, 0.0]);
        assert!(fitted.probability(&clear) > 0.9);
        assert_eq!(label.fitted(&[]), label);
    }

    #[test]
    fn labels_yield_to_similar_labels_that_fit_far_better() {
        let cat = unit(&[1.0, 0.0, 0.0]);
        let dog = unit(&[1.0, 0.4, 0.0]);
        let night = unit(&[0.3, 0.0, 1.0]);
        let similar = similar_labels(&[cat, dog, night]);
        assert!(similar[0][1] && similar[1][0], "cat and dog look alike");
        assert!(!similar[0][2] && !similar[2][0], "cat and night do not");
        assert!(!similar[0][0]);

        let none = [false; 3];
        // A clear cat: dog trails far behind and yields; night, though as far
        // behind, describes something else and stays.
        assert_eq!(
            yielding(&[6.0, 1.0, 1.0], &similar, &none),
            vec![false, true, false]
        );
        // A cat and a dog together score alike: both stay.
        assert_eq!(
            yielding(&[5.0, 3.0, -2.0], &similar, &none),
            vec![false, false, false]
        );
        // A label the user confirmed somewhere never yields.
        let taught = [false, true, false];
        assert_eq!(
            yielding(&[6.0, 1.0, 1.0], &similar, &taught),
            vec![false, false, false]
        );
    }

    #[test]
    fn moments_smooth_their_pictures() {
        let smoothed = smooth(&[0.9, 0.9, 0.9, 0.4]);
        assert!(
            smoothed[3] > 0.5,
            "an unclear picture in a clear moment: {smoothed:?}"
        );
        let lone = smooth(&[0.6, 0.01, 0.01, 0.01]);
        assert!(lone[0] < 0.5, "a weak lone match fades: {lone:?}");
        let strong = smooth(&[0.98, 0.01, 0.01, 0.01]);
        assert!(strong[0] > 0.5, "a clear lone match stays: {strong:?}");
        assert_eq!(smooth(&[0.3]), vec![0.3]);
    }
}
