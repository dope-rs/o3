use crate::base::Either;

impl<L: AsMut<[u8]>, R: AsMut<[u8]>> AsMut<[u8]> for Either<L, R> {
    fn as_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Left(bytes) => bytes.as_mut(),
            Self::Right(bytes) => bytes.as_mut(),
        }
    }
}
