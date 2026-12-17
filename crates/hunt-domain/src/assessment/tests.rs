use std::collections::{BTreeMap, BTreeSet};

use super::*;

fn stmt(id: &str, t: WorkTrait, p: Polarity) -> Statement {
    Statement {
        id: StatementId::parse(id).expect("id"),
        text: format!("statement {id}"),
        trait_id: t,
        polarity: p,
    }
}

fn item(id: &str, left: Statement, right: Statement) -> ForcedChoiceItem {
    ForcedChoiceItem::new(
        ItemId::parse(id).expect("id"),
        left,
        right,
        "why".to_owned(),
        "tip".to_owned(),
    )
    .expect("valid item")
}

fn resp(id: &str, choice: ChoiceStrength) -> ItemResponse {
    ItemResponse {
        item_id: ItemId::parse(id).expect("id"),
        choice,
    }
}

use ChoiceStrength::{MoreLikeLeft, MoreLikeRight, MostLikeLeft, MostLikeRight};
use Polarity::{Negative, NeutralHedged, Positive};
use WorkTrait::{
    Adaptability, AttentionToDetail, CustomerObsession, DeliverResults, OwnershipAndBiasForAction,
    StructuredPlanning,
};

#[test]
fn pair_kind_is_derived_and_invalid_pairings_are_rejected() {
    let p = stmt("a", DeliverResults, Positive);
    let h = stmt("b", Adaptability, NeutralHedged);
    let n = stmt("c", Adaptability, Negative);
    assert_eq!(
        item("i1", p.clone(), h.clone()).pair_kind(),
        PairKind::PositiveVsNeutral
    );
    assert_eq!(
        item("i2", n.clone(), p.clone()).pair_kind(),
        PairKind::PositiveVsNegative
    );
    let h2 = stmt("d", DeliverResults, NeutralHedged);
    for (left, right) in [(h2.clone(), h.clone()), (h2.clone(), n.clone())] {
        assert!(matches!(
            ForcedChoiceItem::new(
                ItemId::parse("bad").expect("id"),
                left,
                right,
                "r".into(),
                "t".into()
            ),
            Err(AssessmentError::InvalidPolarityPairing { .. })
        ));
    }
    let same = stmt("e", DeliverResults, Negative);
    assert!(matches!(
        ForcedChoiceItem::new(
            ItemId::parse("same").expect("id"),
            p,
            same,
            "r".into(),
            "t".into()
        ),
        Err(AssessmentError::SameTraitOnBothSides { .. })
    ));
    // Deserialization re-runs the constructor and rejects a mislabeled pair kind.
    let good = serde_json::to_value(item("i3", stmt("f", DeliverResults, Positive), h))
        .expect("serialize");
    let mut bad = good.clone();
    bad["pair_kind"] = serde_json::json!("negative_vs_negative");
    assert!(serde_json::from_value::<ForcedChoiceItem>(good).is_ok());
    assert!(serde_json::from_value::<ForcedChoiceItem>(bad).is_err());
}

#[test]
fn builtin_corpus_integrity() {
    let corpus = Corpus::builtin();
    let stats = corpus.stats();
    assert!(
        (96..=120).contains(&stats.items),
        "corpus size {}",
        stats.items
    );

    let ids: BTreeSet<&ItemId> = corpus.items().iter().map(ForcedChoiceItem::id).collect();
    assert_eq!(ids.len(), corpus.len(), "item ids are unique");

    // Balanced coverage: every trait appears within 10% of the mean and has every polarity.
    let mean = stats.appearances_per_trait.values().sum::<usize>() / WorkTrait::ALL.len();
    for (t, n) in &stats.appearances_per_trait {
        assert!(
            n.abs_diff(mean) * 10 <= mean,
            "{t} appears {n} times vs mean {mean}"
        );
    }
    let mut polarities: BTreeMap<WorkTrait, BTreeSet<Polarity>> = BTreeMap::new();
    for item in corpus.items() {
        for s in [item.left(), item.right()] {
            polarities.entry(s.trait_id).or_default().insert(s.polarity);
            assert!(!s.text.trim().is_empty());
        }
        assert_eq!(
            Some(item.pair_kind()),
            PairKind::classify(item.left().polarity, item.right().polarity)
        );
    }
    for t in WorkTrait::ALL {
        assert_eq!(polarities[&t].len(), 3, "{t} uses all three polarities");
    }
    for kind in PairKind::ALL {
        assert!(stats.pair_kinds[&kind] >= 10, "{kind} under-represented");
    }

    // Every trait pair is repeated with reworded statements and flipped sides.
    assert_eq!(stats.trait_pairs_covered, 45);
    assert_eq!(stats.trait_pairs_repeated, 45);
    assert_eq!(stats.trait_pairs_flipped, 45);
    let mut by_pair: BTreeMap<TraitPair, Vec<&ForcedChoiceItem>> = BTreeMap::new();
    for item in corpus.items() {
        by_pair.entry(item.trait_pair()).or_default().push(item);
    }
    for items in by_pair.values() {
        let texts: BTreeSet<&StatementId> = items
            .iter()
            .flat_map(|i| [&i.left().id, &i.right().id])
            .collect();
        assert_eq!(texts.len(), items.len() * 2, "repeats are reworded");
    }
}

#[test]
fn polarity_aware_scoring_weights() {
    let corpus = Corpus::from_items(vec![
        item(
            "pp",
            stmt("p1", DeliverResults, Positive),
            stmt("p2", Adaptability, Positive),
        ),
        item(
            "ph",
            stmt("p3", DeliverResults, Positive),
            stmt("h1", Adaptability, NeutralHedged),
        ),
        item(
            "pn",
            stmt("p4", DeliverResults, Positive),
            stmt("n1", Adaptability, Negative),
        ),
        item(
            "nn",
            stmt("n2", DeliverResults, Negative),
            stmt("n3", Adaptability, Negative),
        ),
    ])
    .expect("corpus");
    let c = |id: &str, ch| {
        contribution(
            corpus.get(&ItemId::parse(id).expect("id")).expect("item"),
            ch,
        )
    };

    // Most on a positive: +4 half-points (+2), rejected positive -4.
    let pp = c("pp", MostLikeLeft);
    assert_eq!((pp.left_delta, pp.right_delta), (4, -4));
    let pp_more = c("pp", MoreLikeRight);
    assert_eq!((pp_more.left_delta, pp_more.right_delta), (-2, 2));
    // Hedges carry half weight.
    let ph = c("ph", MostLikeRight);
    assert_eq!((ph.left_delta, ph.right_delta), (-4, 2));
    // Endorsing a negative lowers its trait; rejecting one raises it.
    let pn = c("pn", MostLikeRight);
    assert_eq!((pn.left_delta, pn.right_delta), (-4, -4));
    let pn_ok = c("pn", MostLikeLeft);
    assert_eq!((pn_ok.left_delta, pn_ok.right_delta), (4, 4));
    let nn = c("nn", MoreLikeLeft);
    assert_eq!((nn.left_delta, nn.right_delta), (-2, 2));

    let all_best = ResponseSet::new(
        &corpus,
        &[
            resp("pp", MostLikeLeft),
            resp("ph", MostLikeLeft),
            resp("pn", MostLikeLeft),
            resp("nn", MostLikeRight),
        ],
    )
    .expect("responses");
    let scores = score_traits(&all_best);
    let dr = scores
        .iter()
        .find(|s| s.trait_id == DeliverResults)
        .expect("dr");
    assert_eq!(dr.raw, 4 + 4 + 4 + 4);
    assert_eq!(dr.max_swing, 16);
    assert_eq!(dr.score.value(), 100);
    let ap = scores
        .iter()
        .find(|s| s.trait_id == Adaptability)
        .expect("ap");
    assert_eq!(ap.raw, -4 - 2 + 4 - 4);
    assert_eq!(ap.max_swing, 4 + 2 + 4 + 4);
    // Normalized from [-14, 14]: (-6 + 14) / 28 = 28.6%.
    assert_eq!(ap.score.value(), 29);
    let untouched = scores
        .iter()
        .find(|s| s.trait_id == CustomerObsession)
        .expect("co");
    assert_eq!((untouched.score.value(), untouched.appearances), (50, 0));
}

#[test]
fn response_set_rejects_unknown_and_duplicate_items() {
    let corpus = Corpus::builtin();
    let first = corpus.items()[0].id().as_str().to_owned();
    assert!(matches!(
        ResponseSet::new(corpus, &[resp("nope", MostLikeLeft)]),
        Err(AssessmentError::UnknownItem(_))
    ));
    assert!(matches!(
        ResponseSet::new(
            corpus,
            &[resp(&first, MostLikeLeft), resp(&first, MoreLikeRight)]
        ),
        Err(AssessmentError::DuplicateResponse(_))
    ));
}

fn triangle_corpus() -> Corpus {
    Corpus::from_items(vec![
        item(
            "ab1",
            stmt("a1", OwnershipAndBiasForAction, Positive),
            stmt("b1", StructuredPlanning, Positive),
        ),
        item(
            "ab2",
            stmt("b2", StructuredPlanning, Positive),
            stmt("a2", OwnershipAndBiasForAction, Positive),
        ),
        item(
            "bc",
            stmt("b3", StructuredPlanning, Positive),
            stmt("c1", AttentionToDetail, Positive),
        ),
        item(
            "ca",
            stmt("c2", AttentionToDetail, Positive),
            stmt("a3", OwnershipAndBiasForAction, Positive),
        ),
        item(
            "neg",
            stmt("a4", OwnershipAndBiasForAction, Negative),
            stmt("c3", AttentionToDetail, Negative),
        ),
    ])
    .expect("corpus")
}

#[test]
fn auditor_detects_flipped_reversal_with_citations() {
    let corpus = triangle_corpus();
    // ab1: Ownership (left) Most; ab2 is flipped, and Most-left now favors Planning.
    let rs = ResponseSet::new(
        &corpus,
        &[resp("ab1", MostLikeLeft), resp("ab2", MostLikeLeft)],
    )
    .expect("responses");
    let audit = audit_consistency(&rs);
    assert_eq!(audit.coverage.reversals, 1);
    let Some(ConsistencyFinding::DirectReversal {
        severity,
        earlier,
        later,
        explanation,
        ..
    }) = audit.findings.first()
    else {
        panic!("expected a reversal, got {:?}", audit.findings);
    };
    assert_eq!(*severity, FindingSeverity::Major);
    assert_eq!(earlier.item_id.as_str(), "ab1");
    assert_eq!(later.item_id.as_str(), "ab2");
    assert_eq!(earlier.favored, Some(OwnershipAndBiasForAction));
    assert_eq!(later.favored, Some(StructuredPlanning));
    assert!(explanation.contains("swapped"), "{explanation}");
    assert!(audit.score.value() < 100);

    // Answering the flipped item on the other side is consistent.
    let ok = ResponseSet::new(
        &corpus,
        &[resp("ab1", MostLikeLeft), resp("ab2", MoreLikeRight)],
    )
    .expect("responses");
    let audit = audit_consistency(&ok);
    assert_eq!(audit.coverage.reversals, 0);
    assert_eq!(audit.coverage.comparable_repeats, 1);
    assert_eq!(audit.score.value(), 100);

    // Training feedback flags the conflict on the later answer only.
    let fb = item_feedback(&rs, 1).expect("feedback");
    assert_eq!(fb.conflicts.len(), 1);
    assert_eq!(fb.conflicts[0].earlier_item.as_str(), "ab1");
    assert!(item_feedback(&rs, 0)
        .expect("feedback")
        .conflicts
        .is_empty());
}

#[test]
fn auditor_detects_transitivity_cycle_and_negative_most() {
    let corpus = triangle_corpus();
    // Ownership > Planning, Planning > Detail, Detail > Ownership.
    let rs = ResponseSet::new(
        &corpus,
        &[
            resp("ab1", MostLikeLeft),
            resp("bc", MoreLikeLeft),
            resp("ca", MostLikeLeft),
            resp("neg", MostLikeLeft),
        ],
    )
    .expect("responses");
    let audit = audit_consistency(&rs);
    // The negative-vs-negative answer adds Detail > Ownership evidence; the loop stays.
    assert_eq!(audit.coverage.cycles, 1);
    assert_eq!(audit.coverage.triads_examined, 1);
    let cycle = audit
        .findings
        .iter()
        .find_map(|f| match f {
            ConsistencyFinding::TransitivityCycle { edges, .. } => Some(edges),
            _ => None,
        })
        .expect("cycle finding");
    assert_eq!(cycle.len(), 3);
    assert!(cycle.iter().all(|e| !e.items.is_empty()));
    assert_eq!(audit.coverage.negative_most, 1);
    assert!(audit.findings.iter().any(|f| matches!(
        f,
        ConsistencyFinding::NegativeMostLikeMe { trait_id, .. } if *trait_id == OwnershipAndBiasForAction
    )));

    // A transitive order has no cycle.
    let ordered = ResponseSet::new(
        &corpus,
        &[
            resp("ab1", MostLikeLeft),
            resp("bc", MoreLikeLeft),
            resp("ca", MostLikeRight),
        ],
    )
    .expect("responses");
    let audit = audit_consistency(&ordered);
    assert_eq!(audit.coverage.cycles, 0);
    assert_eq!(audit.score.value(), 100);
}

#[test]
fn session_generation_is_deterministic_and_honors_presets() {
    let corpus = Corpus::builtin();
    let a = generate_session(corpus, SessionPreset::QuickDrill, SessionMode::Training, 42)
        .expect("session");
    let b = generate_session(corpus, SessionPreset::QuickDrill, SessionMode::Training, 42)
        .expect("session");
    let c = generate_session(corpus, SessionPreset::QuickDrill, SessionMode::Training, 43)
        .expect("session");
    assert_eq!(a, b);
    assert_ne!(a.item_ids, c.item_ids);
    assert_eq!(a.item_ids.len(), 15);
    let unique: BTreeSet<_> = a.item_ids.iter().collect();
    assert_eq!(unique.len(), 15);

    // Quick drills include repeated matchups so the auditor has something to compare,
    // and never place two items of the same trait pair back to back.
    let pairs: Vec<TraitPair> = a
        .item_ids
        .iter()
        .map(|id| corpus.get(id).expect("item").trait_pair())
        .collect();
    let distinct: BTreeSet<_> = pairs.iter().collect();
    assert!(
        distinct.len() < pairs.len(),
        "quick drill repeats a matchup"
    );
    assert!(pairs.windows(2).all(|w| w[0] != w[1]));

    let full = generate_session(
        corpus,
        SessionPreset::FullSimulation,
        SessionMode::ExamSimulation,
        7,
    )
    .expect("session");
    assert!((40..=60).contains(&full.item_ids.len()));
    let covered: BTreeSet<WorkTrait> = full
        .item_ids
        .iter()
        .flat_map(|id| {
            let i = corpus.get(id).expect("item");
            [i.left().trait_id, i.right().trait_id]
        })
        .collect();
    assert_eq!(covered.len(), 10);

    let tricky = generate_session(
        corpus,
        SessionPreset::TrickyPairsOnly,
        SessionMode::Training,
        1,
    )
    .expect("session");
    assert!(tricky
        .item_ids
        .iter()
        .all(|id| corpus.get(id).expect("item").pair_kind().is_tricky()));

    let focus = vec![Adaptability, CustomerObsession];
    let weak = generate_session(
        corpus,
        SessionPreset::WeakTraitFocus {
            traits: focus.clone(),
        },
        SessionMode::Training,
        9,
    )
    .expect("session");
    assert!(weak.item_ids.iter().all(|id| focus
        .iter()
        .any(|t| corpus.get(id).expect("item").involves(*t))));

    // Weak-trait focus derives targets from prior scores.
    let prior = ResponseSet::new(
        corpus,
        &a.item_ids
            .iter()
            .map(|id| ItemResponse {
                item_id: id.clone(),
                choice: MostLikeLeft,
            })
            .collect::<Vec<_>>(),
    )
    .expect("responses");
    let scores = score_traits(&prior);
    let preset = SessionPreset::parse("weak_trait_focus", &[], Some(&scores)).expect("preset");
    let SessionPreset::WeakTraitFocus { traits } = &preset else {
        panic!("weak preset");
    };
    assert_eq!(traits, &weakest_traits(&scores, 3));
    assert!(matches!(
        SessionPreset::parse("weak_trait_focus", &[], None),
        Err(AssessmentError::MissingFocusTraits)
    ));
}

#[test]
fn report_role_gap_and_coaching() {
    let corpus = Corpus::builtin();
    let plan = generate_session(
        corpus,
        SessionPreset::FullSimulation,
        SessionMode::ExamSimulation,
        3,
    )
    .expect("session");
    // Always pick the right side with Most: inconsistent on flipped repeats by construction.
    let answers: Vec<ItemResponse> = plan
        .item_ids
        .iter()
        .map(|id| ItemResponse {
            item_id: id.clone(),
            choice: MostLikeRight,
        })
        .collect();
    let rs = ResponseSet::new(corpus, &answers).expect("responses");
    let report = build_report(&rs, RolePreset::AmazonSde);
    assert_eq!(report.answered, plan.item_ids.len());
    assert_eq!(report.traits.len(), 10);
    assert!(!report.principles.is_empty());
    assert_eq!(report.debrief.len(), plan.item_ids.len());
    assert!(report.consistency.coverage.reversals > 0);
    assert!(report.consistency.score.value() < 100);
    assert_eq!(report.role_fit.gaps.len(), 10);
    assert!(report.role_fit.fit.value() <= 100);
    assert!(report.provenance.statement.contains("not official Amazon"));
    assert!(report
        .provenance
        .leadership_principles_url
        .starts_with("https://www.amazon.jobs/"));
    let first = &report.debrief[0].item_id;
    let _ = report.findings_for(first);

    let json = serde_json::to_string(&report).expect("serialize");
    let back: AssessmentReport = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, report);

    // Low scores below band generate trait coaching.
    let low = vec![TraitScore {
        trait_id: CustomerObsession,
        label: "Customer Obsession".into(),
        score: PercentScore::new(30).expect("score"),
        raw: -10,
        max_swing: 20,
        appearances: 5,
    }];
    let fit = RoleFit::evaluate(
        RolePreset::AmazonSde,
        &low,
        PercentScore::new(50).expect("s"),
    );
    assert_eq!(fit.gaps[0].status, GapStatus::Below);
    assert_eq!(fit.gaps[0].delta, -40);
    assert!(fit.recommendations.iter().any(
        |r| r.trait_id == Some(CustomerObsession) && r.priority == RecommendationPriority::High
    ));
    assert!(fit.recommendations.iter().any(|r| r.trait_id.is_none()));
}

#[test]
fn percent_score_and_band_validation() {
    assert!(PercentScore::new(101).is_err());
    assert!(PercentScore::new(-1).is_err());
    assert!(serde_json::from_str::<PercentScore>("150").is_err());
    assert_eq!(PercentScore::from_ratio(1, 3).value(), 33);
    assert_eq!(PercentScore::from_ratio(0, 0).value(), 50);
    assert!(TargetBand::new(80, 20).is_err());
    assert!(serde_json::from_str::<TargetBand>(r#"{"min":80,"max":20}"#).is_err());
    for t in WorkTrait::ALL {
        assert_eq!(WorkTrait::parse(t.as_str()), Ok(t));
        assert!(!t.principles().is_empty());
    }
    for lp in LeadershipPrinciple::ALL {
        let _ = lp.traits();
    }
    assert!(WorkTrait::parse("nope").is_err());
    for c in ChoiceStrength::ALL {
        assert_eq!(ChoiceStrength::parse(c.as_str()), Ok(c));
    }
}

#[test]
#[ignore = "prints corpus statistics"]
fn print_corpus_stats() {
    println!(
        "{}",
        serde_json::to_string_pretty(&Corpus::builtin().stats()).expect("json")
    );
}
