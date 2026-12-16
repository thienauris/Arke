//! QR code of the phone's address.
//! ported from file-transfer-to-android (MIT, ctbot000): internal/qrcode/qrcode.go

/// Modules of the QR code for `text`, row by row (`true` is dark), without the quiet zone.
pub fn qr_matrix(text: &str) -> Vec<Vec<bool>> {
    // Stub: filled in by hd/phone-netqr.
    let _ = text;
    Vec::new()
}
