#[cfg(test)]
#[path = "tls_tests.rs"]
pub(crate) mod tests;

use std::sync::{Arc, OnceLock};

use rustls::client::UnbufferedClientConnection;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::unbuffered::{
    ConnectionState, EncodeError, EncryptError, InsufficientSizeError, UnbufferedStatus,
};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;
use sha2::{Digest, Sha224, Sha256, Sha384, Sha512};
use x509_cert::Certificate;
use x509_cert::der::oid::ObjectIdentifier;
use x509_cert::der::oid::db::rfc5912::{
    ECDSA_WITH_SHA_224, ECDSA_WITH_SHA_256, ECDSA_WITH_SHA_384, ECDSA_WITH_SHA_512, ID_MD_5,
    ID_MGF_1, ID_RSASSA_PSS, ID_SHA_1, ID_SHA_224, ID_SHA_256, ID_SHA_384, ID_SHA_512,
    MD_5_WITH_RSA_ENCRYPTION, SHA_1_WITH_RSA_ENCRYPTION, SHA_224_WITH_RSA_ENCRYPTION,
    SHA_256_WITH_RSA_ENCRYPTION, SHA_384_WITH_RSA_ENCRYPTION, SHA_512_WITH_RSA_ENCRYPTION,
};
use x509_cert::der::{Any, Decode, Reader, TagMode, TagNumber};
use x509_cert::spki::AlgorithmIdentifierOwned;

use crate::buffer_set::{ReadBuffer, WriteBuffer};
use crate::error::{Error, Result};
use crate::opts::Opts;

const CIPHERTEXT_READ_CAPACITY: usize = 64 * 1024;
const CIPHERTEXT_WRITE_LIMIT: usize = 64 * 1024;

pub fn client_config(opts: &Opts) -> Result<Arc<ClientConfig>> {
    match &opts.tls_config {
        Some(config) => Ok(Arc::clone(config)),
        None if opts.tls_mode.requires_certificate_verification() => platform_client_config(),
        None => unverified_client_config(),
    }
}

fn platform_client_config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let config = Arc::new(
        ClientConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth(),
    );
    Ok(Arc::clone(CONFIG.get_or_init(|| config)))
}

fn unverified_client_config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let provider = crypto_provider();
    let config = Arc::new(
        ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification { provider }))
            .with_no_client_auth(),
    );
    Ok(Arc::clone(CONFIG.get_or_init(|| config)))
}

fn crypto_provider() -> Arc<CryptoProvider> {
    // An explicit provider avoids a panic when both aws-lc-rs and ring are
    // enabled in the dependency graph and no process default is installed.
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

#[derive(Debug)]
struct NoCertificateVerification {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn server_name(host: &str) -> Result<ServerName<'static>> {
    ServerName::try_from(host.to_owned())
        .map_err(|e| Error::InvalidOpts(format!("invalid TLS server name {host:?}: {e}")))
}

pub struct TlsStream<S> {
    pub(crate) stream: S,
    connection: UnbufferedClientConnection,
    pub(crate) ciphertext_read: ReadBuffer,
    pub(crate) ciphertext_write: WriteBuffer,
    error: Option<rustls::Error>,
}

impl<S> TlsStream<S> {
    pub fn new(stream: S, host: &str, config: Arc<ClientConfig>) -> Result<Self> {
        Ok(Self {
            stream,
            connection: UnbufferedClientConnection::new(config, server_name(host)?)?,
            ciphertext_read: ReadBuffer::with_capacity(CIPHERTEXT_READ_CAPACITY),
            ciphertext_write: WriteBuffer::default(),
            error: None,
        })
    }

    pub fn is_handshaking(&self) -> bool {
        self.connection.is_handshaking()
    }

    pub fn has_pending_write(&self) -> bool {
        !self.ciphertext_write.is_empty()
    }

    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        tls_server_end_point(self.connection.peer_certificates()?.first()?)
    }

    pub fn step(
        &mut self,
        plaintext_read: &mut ReadBuffer,
        plaintext_write: &mut WriteBuffer,
    ) -> Result<()> {
        loop {
            let UnbufferedStatus { mut discard, state } = self
                .connection
                .process_tls_records(self.ciphertext_read.unread_mut());
            match state {
                Err(error) => {
                    self.error = Some(error);
                    discard = self.ciphertext_read.unread().len();
                }
                Ok(ConnectionState::ReadTraffic(mut traffic)) => {
                    while let Some(record) = traffic.next_record() {
                        let record = record?;
                        discard += record.discard;
                        plaintext_read.extend_from_slice(record.payload);
                    }
                }
                Ok(ConnectionState::EncodeTlsData(mut data)) => {
                    Self::append_ciphertext(&mut self.ciphertext_write, |ciphertext| {
                        data.encode(ciphertext).map_err(|error| match error {
                            EncodeError::InsufficientSize(error) => Some(error),
                            EncodeError::AlreadyEncoded => None,
                        })
                    })?;
                }
                Ok(ConnectionState::TransmitTlsData(data)) => data.done(),
                Ok(ConnectionState::WriteTraffic(mut traffic))
                    if !plaintext_write.is_empty()
                        && self.ciphertext_write.unsent().len() < CIPHERTEXT_WRITE_LIMIT =>
                {
                    let unencrypted = plaintext_write.unsent();
                    let chunk = &unencrypted[..unencrypted.len().min(CIPHERTEXT_WRITE_LIMIT)];
                    Self::append_ciphertext(&mut self.ciphertext_write, |ciphertext| {
                        traffic
                            .encrypt(chunk, ciphertext)
                            .map_err(|error| match error {
                                EncryptError::InsufficientSize(error) => Some(error),
                                EncryptError::EncryptExhausted => None,
                            })
                    })?;
                    let encrypted = chunk.len();
                    plaintext_write.advance(encrypted);
                }
                Ok(_) => {
                    self.ciphertext_read.consume(discard);
                    self.ciphertext_read.discard_consumed();
                    return match self.error.take_if(|_| self.ciphertext_write.is_empty()) {
                        Some(error) if self.connection.is_handshaking() => Err(error.into()),
                        Some(error) => {
                            Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error).into())
                        }
                        None => Ok(()),
                    };
                }
            }
            self.ciphertext_read.consume(discard);
        }
    }

    fn append_ciphertext(
        ciphertext_write: &mut WriteBuffer,
        mut write: impl FnMut(&mut [u8]) -> std::result::Result<usize, Option<InsufficientSizeError>>,
    ) -> Result<()> {
        let start = ciphertext_write.bytes.len();
        loop {
            match write(&mut ciphertext_write.bytes[start..]) {
                Ok(written) => {
                    ciphertext_write.bytes.truncate(start + written);
                    return Ok(());
                }
                Err(Some(InsufficientSizeError { required_size })) => {
                    ciphertext_write.bytes.resize(start + required_size, 0);
                }
                Err(None) => return Err(rustls::Error::EncryptError.into()),
            }
        }
    }
}

pub fn tls_server_end_point(certificate: &CertificateDer<'_>) -> Option<Vec<u8>> {
    let parsed_certificate = Certificate::from_der(certificate).ok()?;
    let signature_algorithm = parsed_certificate.signature_algorithm();
    let hash_algorithm = match signature_algorithm.oid {
        MD_5_WITH_RSA_ENCRYPTION => ID_MD_5,
        SHA_1_WITH_RSA_ENCRYPTION => ID_SHA_1,
        SHA_224_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_224 => ID_SHA_224,
        SHA_256_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_256 => ID_SHA_256,
        SHA_384_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_384 => ID_SHA_384,
        SHA_512_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_512 => ID_SHA_512,
        ID_RSASSA_PSS => rsassa_pss_hash_algorithm(signature_algorithm.parameters.as_ref()?)?,
        _ => return None,
    };
    match hash_algorithm {
        ID_MD_5 | ID_SHA_1 | ID_SHA_256 => Some(Sha256::digest(certificate).to_vec()),
        ID_SHA_224 => Some(Sha224::digest(certificate).to_vec()),
        ID_SHA_384 => Some(Sha384::digest(certificate).to_vec()),
        ID_SHA_512 => Some(Sha512::digest(certificate).to_vec()),
        _ => None,
    }
}

fn rsassa_pss_hash_algorithm(parameters: &Any) -> Option<ObjectIdentifier> {
    let (hash_algorithm, mask_gen_algorithm) = parameters
        .sequence(|reader| {
            let hash_algorithm = reader
                .context_specific::<AlgorithmIdentifierOwned>(TagNumber(0), TagMode::Explicit)?;
            let mask_gen_algorithm = reader
                .context_specific::<AlgorithmIdentifierOwned>(TagNumber(1), TagMode::Explicit)?;
            reader.read_slice(reader.remaining_len())?;
            Ok::<_, x509_cert::der::Error>((hash_algorithm, mask_gen_algorithm))
        })
        .ok()?;
    let hash_algorithm = hash_algorithm.map_or(ID_SHA_1, |algorithm| algorithm.oid);
    let mask_gen_hash_algorithm = match mask_gen_algorithm {
        Some(algorithm) if algorithm.oid == ID_MGF_1 => {
            algorithm
                .parameters?
                .decode_as::<AlgorithmIdentifierOwned>()
                .ok()?
                .oid
        }
        Some(_) => return None,
        None => ID_SHA_1,
    };
    (hash_algorithm == mask_gen_hash_algorithm).then_some(hash_algorithm)
}
