//! The tags ("S1", "S2"...) the transcript carries for the speakers told apart.

/// The tag of local cluster `cluster`.
pub fn tag_for_cluster(cluster: usize) -> String {
    format!("S{}", cluster + 1)
}

/// The cluster behind a tag ("S3" → 2).
pub fn cluster_of(tag: &str) -> Option<usize> {
    tag.strip_prefix('S')?.parse::<usize>().ok()?.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_clusters_round_trip() {
        assert_eq!((tag_for_cluster(0), tag_for_cluster(11)), ("S1".to_string(), "S12".to_string()));
        assert_eq!((cluster_of("S1"), cluster_of("S12")), (Some(0), Some(11)));
        assert_eq!((cluster_of("S0"), cluster_of("x")), (None, None));
    }
}
