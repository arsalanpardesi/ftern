//! ISO 4217 currencies and their minor units (spec 03 §3).

/// Code and minor unit for active ISO 4217 currencies. Funds codes and precious metals are
/// included where they are commonly used in finance data.
const ISO: &str = "AED2 AFN2 ALL2 AMD2 ANG2 AOA2 ARS2 AUD2 AWG2 AZN2 BAM2 BBD2 BDT2 BGN2 BHD3 BIF0 \
BMD2 BND2 BOB2 BOV2 BRL2 BSD2 BTN2 BWP2 BYN2 BZD2 CAD2 CDF2 CHE2 CHF2 CHW2 CLF4 CLP0 CNY2 COP2 COU2 \
CRC2 CUP2 CVE2 CZK2 DJF0 DKK2 DOP2 DZD2 EGP2 ERN2 ETB2 EUR2 FJD2 FKP2 GBP2 GEL2 GHS2 GIP2 GMD2 GNF0 \
GTQ2 GYD2 HKD2 HNL2 HTG2 HUF2 IDR2 ILS2 INR2 IQD3 IRR2 ISK0 JMD2 JOD3 JPY0 KES2 KGS2 KHR2 KMF0 KPW2 \
KRW0 KWD3 KYD2 KZT2 LAK2 LBP2 LKR2 LRD2 LSL2 LYD3 MAD2 MDL2 MGA2 MKD2 MMK2 MNT2 MOP2 MRU2 MUR2 MVR2 \
MWK2 MXN2 MXV2 MYR2 MZN2 NAD2 NGN2 NIO2 NOK2 NPR2 NZD2 OMR3 PAB2 PEN2 PGK2 PHP2 PKR2 PLN2 PYG0 QAR2 \
RON2 RSD2 RUB2 RWF0 SAR2 SBD2 SCR2 SDG2 SEK2 SGD2 SHP2 SLE2 SOS2 SRD2 SSP2 STN2 SVC2 SYP2 SZL2 THB2 \
TJS2 TMT2 TND3 TOP2 TRY2 TTD2 TWD2 TZS2 UAH2 UGX0 USD2 USN2 UYI0 UYU2 UYW4 UZS2 VED2 VES2 VND0 VUV0 \
WST2 XAF0 XCD2 XCG2 XOF0 XPF0 YER2 ZAR2 ZMW2 ZWG2 XAU0 XAG0 XPT0 XPD0";

/// Minor unit of an ISO 4217 code, or `None` when the code is not in the table.
pub fn iso_minor(code: &str) -> Option<u8> {
    if code.len() != 3 {
        return None;
    }
    ISO.split_whitespace().find(|e| &e[..3] == code).and_then(|e| e[3..].parse().ok())
}

/// A code is well formed when it is three ASCII capital letters.
pub fn is_code(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase())
}

/// Private codes a workspace may declare (`X[A-Z]{2}` not already in ISO).
pub fn is_private_code(code: &str) -> bool {
    is_code(code) && code.starts_with('X') && iso_minor(code).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minors() {
        assert_eq!(iso_minor("USD"), Some(2));
        assert_eq!(iso_minor("JPY"), Some(0));
        assert_eq!(iso_minor("BHD"), Some(3));
        assert_eq!(iso_minor("CLF"), Some(4));
        assert_eq!(iso_minor("QQQ"), None);
        assert!(is_private_code("XPZ"));
        assert!(!is_private_code("XAU"));
    }
}
