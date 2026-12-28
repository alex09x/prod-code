/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::Condition;

impl Condition {
    /// `unix` for `unix` or `all(unix, test)`.
    pub fn or(&self, other: &Self) -> Self {
        match (self.implies(other), other.implies(self)) {
            (true, _) => other.clone(),
            (_, true) => self.clone(),
            _ => {
                let parts = [self, other].map(|it| match it {
                    Self::Any(parts) => parts.clone(),
                    one => vec![one.clone()],
                });
                let mut all = parts.concat();
                while let Some((one, two, both)) = Self::halves(&all) {
                    all.remove(two);
                    all[one] = both;
                }
                // `any(all(not(unix), fast), unix)` is `any(fast, unix)`.
                let is_met = |it: &Self| all.contains(&it.clone().not());
                let shorter = all.iter().map(|it| match it {
                    Self::All(parts) => {
                        Self::all(parts.iter().filter(|it| !is_met(it)).cloned().collect())
                    }
                    one => one.clone(),
                });
                Self::any(shorter.collect())
            }
        }
    }

    /// Two of these that are one condition: `all(unix, fast)` and `all(unix, not(fast))` are `unix`.
    fn halves(all: &[Self]) -> Option<(usize, usize, Self)> {
        let parts = |it: &Self| match it {
            Self::All(parts) => parts.clone(),
            one => vec![one.clone()],
        };
        let pairs = (0..all.len()).flat_map(|two| (0..two).map(move |one| (one, two)));
        pairs.into_iter().find_map(|(one, two)| {
            let both = [parts(&all[one]), parts(&all[two])];
            let rest = |own: usize| {
                let own = both[own].iter().filter(|it| !both[1 - own].contains(it));
                Self::all(own.cloned().collect())
            };
            let common = both[0].iter().filter(|it| both[1].contains(it));
            (rest(0) == rest(1).not()).then(|| (one, two, Self::all(common.cloned().collect())))
        })
    }
}
