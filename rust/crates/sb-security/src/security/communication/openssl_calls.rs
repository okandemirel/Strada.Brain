//! The two calls of Node's `X509Certificate` that rust-openssl has no safe form of. This is the
//! one place of these two files with `unsafe`.
#![allow(unsafe_code)]

use std::os::raw::{c_char, c_int, c_void};
use std::ptr;

use foreign_types::{ForeignType, ForeignTypeRef};
use openssl::error::ErrorStack;
use openssl::x509::{X509, X509Ref};

unsafe extern "C" {
    fn PEM_read_bio_X509_AUX(
        bio: *mut openssl_sys::BIO,
        out: *mut *mut openssl_sys::X509,
        password: Option<unsafe extern "C" fn(*mut c_char, c_int, c_int, *mut c_void) -> c_int>,
        data: *mut c_void,
    ) -> *mut openssl_sys::X509;
    fn X509_check_ca(cert: *mut openssl_sys::X509) -> c_int;
}

/// Node asks nobody for a password.
unsafe extern "C" fn no_password(_: *mut c_char, _: c_int, _: c_int, _: *mut c_void) -> c_int {
    0
}

fn read_pem(bytes: &[u8]) -> Option<X509> {
    let length = c_int::try_from(bytes.len()).ok()?;
    // SAFETY: the BIO reads `bytes`, which outlives it, and is freed before this returns. A
    // certificate that comes back is owned by nobody else.
    unsafe {
        let bio = openssl_sys::BIO_new_mem_buf(bytes.as_ptr().cast(), length);
        if bio.is_null() {
            return None;
        }
        let cert = PEM_read_bio_X509_AUX(bio, ptr::null_mut(), Some(no_password), ptr::null_mut());
        openssl_sys::BIO_free_all(bio);
        (!cert.is_null()).then(|| X509::from_ptr(cert))
    }
}

/// `new X509Certificate(bytes)`: PEM first, then DER.
pub(super) fn read_certificate(bytes: &[u8]) -> Option<X509> {
    let cert = read_pem(bytes).or_else(|| X509::from_der(bytes).ok());
    // What failed on the way is not left for a later call to report.
    drop(ErrorStack::get());
    cert
}

/// `certificate.ca`.
pub(super) fn is_ca(cert: &X509Ref) -> bool {
    // SAFETY: the pointer is that of a certificate that is alive for the call.
    let answer = unsafe { X509_check_ca(cert.as_ptr()) };
    drop(ErrorStack::get());
    answer == 1
}
