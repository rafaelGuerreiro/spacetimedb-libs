use crate::{ItemKind, key::validate_key};
use stdb_error::{DbError, DbResult};
use stdb_validate::validate;

struct Slot<K> {
    kind: K,
    before: u64,
    after: u64,
}

fn push_unique<K: PartialEq + Copy>(kinds: &mut Vec<K>, kind: K) {
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

fn members<K: ItemKind>(kind: K) -> Vec<K> {
    let mut unique = Vec::new();
    for &member in kind.spend_group() {
        push_unique(&mut unique, member);
    }
    if unique.is_empty() {
        unique.push(kind);
    }
    unique
}

pub(crate) fn touched<K: ItemKind>(costs: &[(K, u64)], gains: &[(K, u64)]) -> Vec<K> {
    let mut kinds = Vec::new();
    for &(kind, _) in costs {
        for member in members(kind) {
            push_unique(&mut kinds, member);
        }
    }
    for &(kind, _) in gains {
        push_unique(&mut kinds, kind);
    }
    kinds
}

pub(crate) fn validate_kind<K: ItemKind>(kind: K) -> DbResult<()> {
    validate_key("kind", kind.key())?;
    for member in members(kind) {
        validate_key("spend group member", member.key())?;
    }
    Ok(())
}

pub(crate) fn validate_lines<K: ItemKind>(lines: &[(K, u64)]) -> DbResult<()> {
    for &(kind, amount) in lines {
        validate_kind(kind)?;
        validate()
            .number::<u64>()
            .name(&format!("amount of '{}'", kind.key()))
            .min(1)
            .validate(amount)?;
    }
    Ok(())
}

fn slot_of<K: ItemKind>(slots: &mut [Slot<K>], kind: K) -> DbResult<&mut Slot<K>> {
    slots
        .iter_mut()
        .find(|slot| slot.kind == kind)
        .ok_or_else(|| DbError::internal(format!("{kind:?} was not loaded before planning")))
}

fn spend_line<K: ItemKind>(slots: &mut [Slot<K>], kind: K, need: u64) -> DbResult<()> {
    let group = members(kind);
    let mut have: u128 = 0;
    for &member in &group {
        have += u128::from(slot_of(slots, member)?.after);
    }
    if have < u128::from(need) {
        return Err(DbError::Conflict(format!(
            "insufficient '{}': have {have}, need {need}",
            kind.key()
        )));
    }

    let mut remaining = need;
    for member in group {
        let slot = slot_of(slots, member)?;
        let taken = slot.after.min(remaining);
        slot.after -= taken;
        remaining -= taken;
    }
    Ok(())
}

fn gain_line<K: ItemKind>(slots: &mut [Slot<K>], kind: K, amount: u64) -> DbResult<()> {
    let slot = slot_of(slots, kind)?;
    slot.after = slot.after.checked_add(amount).ok_or_else(|| {
        DbError::Conflict(format!(
            "'{}' would overflow: have {}, adding {amount}",
            kind.key(),
            slot.after
        ))
    })?;
    Ok(())
}

pub(crate) fn plan<K: ItemKind>(current: &[(K, u64)], costs: &[(K, u64)], gains: &[(K, u64)]) -> DbResult<Vec<(K, u64)>> {
    let mut slots: Vec<Slot<K>> = touched(costs, gains)
        .into_iter()
        .map(|kind| {
            let before = current
                .iter()
                .find(|(known, _)| *known == kind)
                .map_or(0, |&(_, amount)| amount);
            Slot {
                kind,
                before,
                after: before,
            }
        })
        .collect();

    for &(kind, need) in costs {
        spend_line(&mut slots, kind, need)?;
    }
    for &(kind, amount) in gains {
        gain_line(&mut slots, kind, amount)?;
    }

    Ok(slots
        .into_iter()
        .filter(|slot| slot.after != slot.before)
        .map(|slot| (slot.kind, slot.after))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Gold,
        FreeGem,
        PaidGem,
        Wallet,
        Coin,
        Cursed,
        Blank,
    }

    impl ItemKind for Kind {
        fn key(self) -> &'static str {
            match self {
                Kind::Gold => "gold",
                Kind::FreeGem => "gem_free",
                Kind::PaidGem => "gem_paid",
                Kind::Wallet => "wallet",
                Kind::Coin => "coin",
                Kind::Cursed => "cursed",
                Kind::Blank => "",
            }
        }

        fn from_key(key: &str) -> Option<Self> {
            [
                Kind::Gold,
                Kind::FreeGem,
                Kind::PaidGem,
                Kind::Wallet,
                Kind::Coin,
                Kind::Cursed,
                Kind::Blank,
            ]
            .into_iter()
            .find(|kind| kind.key() == key)
        }

        fn spend_group(self) -> &'static [Self] {
            match self {
                Kind::PaidGem | Kind::Wallet => &[Kind::FreeGem, Kind::PaidGem],
                Kind::Coin => &[Kind::Coin, Kind::Coin],
                Kind::Cursed => &[Kind::Blank],
                _ => &[],
            }
        }
    }

    fn amount_of(changes: &[(Kind, u64)], kind: Kind) -> Option<u64> {
        changes.iter().find(|(known, _)| *known == kind).map(|&(_, amount)| amount)
    }

    #[test]
    fn duplicate_cost_lines_see_what_earlier_lines_left() {
        let current = [(Kind::Gold, 5)];
        let changes = plan(&current, &[(Kind::Gold, 3), (Kind::Gold, 2)], &[]).expect("5 covers 3 + 2");
        assert_eq!(changes, vec![(Kind::Gold, 0)]);

        let err = plan(&current, &[(Kind::Gold, 3), (Kind::Gold, 3)], &[]).expect_err("5 does not cover 3 + 3");
        assert_eq!(err.to_string(), "E409: insufficient 'gold': have 2, need 3");
    }

    #[test]
    fn free_kind_drains_before_paid_kind() {
        let current = [(Kind::FreeGem, 2), (Kind::PaidGem, 5)];
        let changes = plan(&current, &[(Kind::PaidGem, 4)], &[]).expect("7 covers 4");
        assert_eq!(amount_of(&changes, Kind::FreeGem), Some(0));
        assert_eq!(amount_of(&changes, Kind::PaidGem), Some(3));
    }

    #[test]
    fn lines_sharing_a_group_member_see_each_other() {
        let current = [(Kind::FreeGem, 2), (Kind::PaidGem, 4)];
        let changes = plan(&current, &[(Kind::PaidGem, 3), (Kind::Wallet, 3)], &[]).expect("6 covers 3 + 3");
        assert_eq!(amount_of(&changes, Kind::FreeGem), Some(0));
        assert_eq!(amount_of(&changes, Kind::PaidGem), Some(0));

        let err = plan(&current, &[(Kind::PaidGem, 3), (Kind::Wallet, 4)], &[]).expect_err("6 does not cover 3 + 4");
        assert_eq!(err.to_string(), "E409: insufficient 'wallet': have 3, need 4");
    }

    #[test]
    fn a_kind_that_is_cost_and_gain_nets_out() {
        let current = [(Kind::Gold, 5)];
        let changes = plan(&current, &[(Kind::Gold, 5)], &[(Kind::Gold, 8)]).expect("cost then gain");
        assert_eq!(changes, vec![(Kind::Gold, 8)]);

        let unchanged = plan(&current, &[(Kind::Gold, 5)], &[(Kind::Gold, 5)]).expect("cost then gain");
        assert!(unchanged.is_empty());
    }

    #[test]
    fn a_shortfall_on_the_second_line_leaves_the_plan_empty() {
        let current = [(Kind::Gold, 5), (Kind::FreeGem, 1)];
        let result = plan(&current, &[(Kind::Gold, 5), (Kind::FreeGem, 2)], &[(Kind::PaidGem, 1)]);
        assert!(matches!(result, Err(DbError::Conflict(_))));
    }

    #[test]
    fn award_overflow_is_an_error() {
        let current = [(Kind::Gold, u64::MAX - 1)];
        let err = plan(&current, &[], &[(Kind::Gold, 2)]).expect_err("overflows u64");
        assert_eq!(
            err.to_string(),
            format!("E409: 'gold' would overflow: have {}, adding 2", u64::MAX - 1)
        );
    }

    #[test]
    fn group_balance_above_u64_does_not_overflow() {
        let current = [(Kind::FreeGem, u64::MAX), (Kind::PaidGem, u64::MAX)];
        let changes = plan(&current, &[(Kind::Wallet, u64::MAX)], &[]).expect("the group holds twice u64::MAX");
        assert_eq!(amount_of(&changes, Kind::FreeGem), Some(0));
        assert_eq!(amount_of(&changes, Kind::PaidGem), None);
    }

    #[test]
    fn a_line_with_amount_zero_is_refused() {
        let err = validate_lines(&[(Kind::Gold, 0)]).expect_err("zero amount");
        assert!(matches!(err, DbError::Validation(_)));
    }

    #[test]
    fn a_group_listing_a_member_twice_charges_in_full() {
        let current = [(Kind::Coin, 5)];
        let err = plan(&current, &[(Kind::Coin, 8)], &[]).expect_err("5 does not cover 8");
        assert_eq!(err.to_string(), "E409: insufficient 'coin': have 5, need 8");
    }

    #[test]
    fn a_malformed_group_member_key_is_refused() {
        let err = validate_lines(&[(Kind::Cursed, 1)]).expect_err("the group lists a member with an empty key");
        assert!(matches!(err, DbError::Validation(_)));
    }
}
