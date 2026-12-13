use std::cmp::Ordering;

pub(crate) fn sort_order(
    mode: crate::cli::SortMode,
    len: usize,
    metrics: impl Fn(usize) -> (f64, f64, f64),
) -> Vec<usize> {
    let mut order = (0..len).collect::<Vec<_>>();
    if mode == crate::cli::SortMode::Default {
        return order;
    }
    order.sort_by(|&left, &right| {
        compare_metrics(mode, metrics(left), metrics(right)).then_with(|| left.cmp(&right))
    });
    order
}

fn compare_metrics(
    mode: crate::cli::SortMode,
    left: (f64, f64, f64),
    right: (f64, f64, f64),
) -> Ordering {
    let (left_loss, left_avg, left_mdev) = left;
    let (right_loss, right_avg, right_mdev) = right;
    match mode {
        crate::cli::SortMode::Default => Ordering::Equal,
        crate::cli::SortMode::Loss => left_loss
            .total_cmp(&right_loss)
            .then_with(|| left_avg.total_cmp(&right_avg))
            .then_with(|| left_mdev.total_cmp(&right_mdev)),
        crate::cli::SortMode::Avg => left_avg
            .total_cmp(&right_avg)
            .then_with(|| left_loss.total_cmp(&right_loss))
            .then_with(|| left_mdev.total_cmp(&right_mdev)),
        crate::cli::SortMode::Mdev => left_mdev
            .total_cmp(&right_mdev)
            .then_with(|| left_avg.total_cmp(&right_avg))
            .then_with(|| left_loss.total_cmp(&right_loss)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::SortMode;

    #[test]
    fn each_mode_sorts_by_its_precedence_and_keeps_input_order_for_ties() {
        let metrics = [
            (2.0, 20.0, 2.0),
            (1.0, 30.0, 1.0),
            (1.0, 10.0, 3.0),
            (2.0, 10.0, 1.0),
            (1.0, 10.0, 3.0),
        ];
        let order = |mode| sort_order(mode, metrics.len(), |index| metrics[index]);

        assert_eq!(order(SortMode::Default), [0, 1, 2, 3, 4]);
        assert_eq!(order(SortMode::Loss), [2, 4, 1, 3, 0]);
        assert_eq!(order(SortMode::Avg), [2, 4, 3, 0, 1]);
        assert_eq!(order(SortMode::Mdev), [3, 1, 0, 2, 4]);
    }
}
