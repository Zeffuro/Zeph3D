use crate::{Command, Error, Input, MOVE};

const STATE_SIZE: usize = 16;
const STATE_MAGIC: &[u8; 4] = b"ZGP1";
const HALF_CYCLE: u32 = 120;
const CYCLE: u32 = 2 * HALF_CYCLE;

pub const INITIAL_POSITION: [f32; 3] = [-2.2, 0.65, 0.0];

pub struct Logic {
    speed: u32,
    tick: u64,
    phase: u32,
}

impl Logic {
    pub fn new(speed: u32) -> Self {
        Self {
            speed: speed % CYCLE,
            tick: 0,
            phase: 0,
        }
    }

    pub fn step(&mut self, input: Input) -> Result<Command, Error> {
        check_tick(self.tick, input.tick)?;
        if input.actor == 0 {
            return Err(Error::BadActor);
        }
        self.tick = input.tick;
        self.phase = (self.phase + self.speed) % CYCLE;
        let progress = self.phase.min(CYCLE - self.phase) as f32 / HALF_CYCLE as f32;
        let [left, y, z] = INITIAL_POSITION;
        Ok(Command {
            entity: input.actor,
            position: [left - 2.0 * left * progress, y, z],
            op: MOVE,
        })
    }

    pub fn save(&self, out: &mut [u8]) -> Result<usize, Error> {
        let bytes = out.get_mut(..STATE_SIZE).ok_or(Error::BadState)?;
        bytes[..4].copy_from_slice(STATE_MAGIC);
        bytes[4..8].copy_from_slice(&self.phase.to_le_bytes());
        bytes[8..].copy_from_slice(&self.tick.to_le_bytes());
        Ok(STATE_SIZE)
    }

    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() != STATE_SIZE || !bytes.starts_with(STATE_MAGIC) {
            return Err(Error::BadState);
        }
        let phase = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if phase >= CYCLE {
            return Err(Error::BadState);
        }
        self.phase = phase;
        self.tick = u64::from_le_bytes(bytes[8..].try_into().unwrap());
        Ok(())
    }
}

pub(crate) fn check_tick(last: u64, tick: u64) -> Result<(), Error> {
    let expected = last.checked_add(1).ok_or(Error::TickOverflow)?;
    if tick == expected {
        Ok(())
    } else {
        Err(Error::BadTick { expected, tick })
    }
}
