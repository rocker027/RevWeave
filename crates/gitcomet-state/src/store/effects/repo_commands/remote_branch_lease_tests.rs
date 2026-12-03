use super::pair_branches_with_tips;
use gitcomet_core::domain::CommitId;

fn tip(fill: &str) -> CommitId {
    CommitId(fill.repeat(40).into())
}

#[test]
fn each_branch_is_paired_with_its_own_expected_commit() {
    let paired = pair_branches_with_tips(
        vec!["feat/a".into(), "feat/b".into()],
        vec![tip("a"), tip("b")],
    )
    .unwrap();

    assert_eq!(
        paired,
        vec![
            ("feat/a".to_string(), tip("a")),
            ("feat/b".to_string(), tip("b"))
        ]
    );
}

#[test]
fn a_tip_list_that_does_not_cover_every_branch_refuses_the_whole_delete() {
    assert!(
        pair_branches_with_tips(vec!["feat/a".into(), "feat/b".into()], vec![tip("a")]).is_err()
    );
    assert!(pair_branches_with_tips(vec!["feat/a".into()], vec![tip("a"), tip("b")]).is_err());
}
