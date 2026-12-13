use crate::base::Either;

impl<L: AsRef<[u8]>, R: AsRef<[u8]>> AsRef<[u8]> for Either<L, R> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Left(bytes) => bytes.as_ref(),
            Self::Right(bytes) => bytes.as_ref(),
        }
    }
}
