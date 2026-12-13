use std::cmp::Ordering;

pub(crate) fn quality_order(len: usize, metrics: impl Fn(usize) -> (f64, f64, f64)) -> Vec<usize> {
    let mut order = (0..len).collect::<Vec<_>>();
    order.sort_by(|&left, &right| compare_metrics(metrics(left), metrics(right)));
    order
}

fn compare_metrics(left: (f64, f64, f64), right: (f64, f64, f64)) -> Ordering {
    let (left_loss, left_avg, left_mdev) = left;
    let (right_loss, right_avg, right_mdev) = right;
    left_loss
        .total_cmp(&right_loss)
        .then_with(|| left_avg.total_cmp(&right_avg))
        .then_with(|| left_mdev.total_cmp(&right_mdev))
}
