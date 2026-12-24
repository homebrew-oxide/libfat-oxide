// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

/// A date with a time in the time zone of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub year: u16,
    /// From 1 to 12.
    pub month: u8,
    /// From 1 to 31.
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Year from which FAT counts.
const FIRST_YEAR: u16 = 1980;

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

impl DateTime {
    /// Converts seconds since 1970.
    pub fn from_unix(seconds: u64) -> Self {
        // Years start in March here, so that leap days are at their end. An era has 400 years.
        let days = seconds / SECONDS_PER_DAY + 719_468;
        let time = seconds % SECONDS_PER_DAY;
        let day_of_era = days % 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month = (5 * day_of_year + 2) / 153;
        let year = days / 146_097 * 400 + year_of_era + u64::from(month >= 10);
        Self {
            year: year.try_into().unwrap_or(u16::MAX),
            month: if month < 10 { month + 3 } else { month - 9 } as u8,
            day: (day_of_year - (153 * month + 2) / 5 + 1) as u8,
            hour: (time / 3600) as u8,
            minute: (time / 60 % 60) as u8,
            second: (time % 60) as u8,
        }
    }

    /// Converts to seconds since 1970. Earlier dates are 0.
    #[doc(alias = "_FAT_filetime_to_time_t")]
    pub fn to_unix(self) -> u64 {
        let month = u64::from(self.month);
        let year = u64::from(self.year) - u64::from(month <= 2 && self.year > 0);
        let year_of_era = year % 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + u64::from(self.day.max(1)) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        let days = (year / 400 * 146_097 + day_of_era).saturating_sub(719_468);
        let time = u64::from(self.hour) * 3600 + u64::from(self.minute) * 60;
        days * SECONDS_PER_DAY + time + u64::from(self.second)
    }

    /// The date and the time as directory entries have them, or zeros for what they cannot store.
    #[doc(alias = "_FAT_filetime_getDateFromRTC")]
    #[doc(alias = "_FAT_filetime_getTimeFromRTC")]
    pub(crate) fn pack(self) -> (u16, u16) {
        let is_valid = (FIRST_YEAR..FIRST_YEAR + 128).contains(&self.year)
            && (1..=12).contains(&self.month)
            && (1..=31).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60;
        if !is_valid {
            return (0, 0);
        }
        let [month, day, hour, minute, second] =
            [self.month, self.day, self.hour, self.minute, self.second].map(u16::from);
        let date = (self.year - FIRST_YEAR) << 9 | month << 5 | day;
        (date, hour << 11 | minute << 5 | (second / 2))
    }

    /// Opposite of [`pack`](Self::pack). There is no date if the fields make no sense.
    pub(crate) fn unpack(date: u16, time: u16) -> Option<Self> {
        let unpacked = Self {
            year: FIRST_YEAR + (date >> 9),
            month: (date >> 5 & 0x0f) as u8,
            day: (date & 0x1f) as u8,
            hour: (time >> 11) as u8,
            minute: (time >> 5 & 0x3f) as u8,
            second: (time & 0x1f) as u8 * 2,
        };
        (unpacked.pack() == (date, time) && date != 0).then_some(unpacked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_seconds() {
        let date = |year, month, day, hour, minute, second| DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        for (seconds, expected) in [
            (0, date(1970, 1, 1, 0, 0, 0)),
            (951_782_400, date(2000, 2, 29, 0, 0, 0)),
            (951_868_799, date(2000, 2, 29, 23, 59, 59)),
            (1_709_251_199, date(2024, 2, 29, 23, 59, 59)),
            (4_107_542_400, date(2100, 3, 1, 0, 0, 0)),
        ] {
            assert_eq!(DateTime::from_unix(seconds), expected);
            assert_eq!(expected.to_unix(), seconds);
        }
        for day in 0..100_000 {
            let seconds = day * SECONDS_PER_DAY + day % SECONDS_PER_DAY;
            assert_eq!(DateTime::from_unix(seconds).to_unix(), seconds);
        }
    }

    #[test]
    fn packs_for_directory_entries() {
        let time = DateTime::from_unix(1_709_251_199);
        assert_eq!(time.pack(), (44 << 9 | 2 << 5 | 29, 23 << 11 | 59 << 5 | 29));
        let (date, seconds) = time.pack();
        assert_eq!(DateTime::unpack(date, seconds), Some(DateTime { second: 58, ..time }));
        assert_eq!(DateTime::from_unix(0).pack(), (0, 0));
        for (date, time) in [(0, 0), (1, 0), (13 << 5 | 1, 0), (0x21, 24 << 11), (0x21, 30)] {
            assert_eq!(DateTime::unpack(date, time), None);
        }
    }
}
