use crate::buffer::hold::Overflow;

/// Logical ranges, resident admission bytes, and disposable runtime owners.
/// Split owners may each charge their complete backing: `resident_bytes` is an
/// admission charge, not a unique-allocation count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Charge {
    pub logical: usize,
    pub resident: usize,
    pub owners: usize,
}

impl<const N: usize> From<Charge> for [Charge; N]
where
    Charge: From<[Charge; N]>,
{
    fn from(charge: Charge) -> Self {
        [charge; N]
    }
}

impl From<[Charge; 0]> for Charge {
    fn from([]: [Charge; 0]) -> Self {
        Self::default()
    }
}

impl From<[Charge; 1]> for Charge {
    fn from([charge]: [Charge; 1]) -> Self {
        charge
    }
}

impl Charge {
    /// Constructs an exact delta already committed by an ownership authority.
    /// Partial deltas are valid because the authority has already proved them.
    pub const fn from_commit(logical: usize, resident: usize, owners: usize) -> Self {
        Self {
            logical,
            resident,
            owners,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.logical == 0 && self.resident == 0 && self.owners == 0
    }

    /// Projects one resident owner. Borrowed and static ranges have no resident
    /// backing and therefore produce no runtime ownership mutation.
    pub const fn from_owner(logical: usize, resident: usize) -> Self {
        if logical == 0 || resident == 0 {
            Self::from_commit(0, 0, 0)
        } else {
            Self::from_commit(logical, resident, 1)
        }
    }

    /// Projects a zero-copy split of an already-accounted logical range.
    pub const fn from_split(resident: usize) -> Self {
        if resident == 0 {
            Self::from_commit(0, 0, 0)
        } else {
            Self::from_commit(0, resident, 1)
        }
    }

    /// Combines two charges without erasing the first overflowing component.
    pub const fn try_add(self, other: Self) -> Result<Self, Overflow> {
        let Some(logical) = self.logical.checked_add(other.logical) else {
            return Err(Overflow::Logical {
                left: self.logical,
                right: other.logical,
            });
        };
        let Some(resident) = self.resident.checked_add(other.resident) else {
            return Err(Overflow::Resident {
                left: self.resident,
                right: other.resident,
            });
        };
        let Some(owners) = self.owners.checked_add(other.owners) else {
            return Err(Overflow::Owners {
                left: self.owners,
                right: other.owners,
            });
        };
        Ok(Self::from_commit(logical, resident, owners))
    }
}

const _: () = assert!(core::mem::size_of::<Charge>() == 3 * core::mem::size_of::<usize>());
