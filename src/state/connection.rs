//! Connection startup and authentication state machine.

use std::borrow::Cow;

use crate::error::{ClientSideAuthError, Error, Result, TlsError};
#[cfg(feature = "auth-gss")]
use crate::gss::{GssClient, GssStep};
use crate::opts::Opts;
use crate::protocol::backend::{
    AuthenticationMessage, BackendKeyData, ErrorResponse, NegotiateProtocolVersion,
    ParameterStatus, RawMessage, ReadyForQuery, msg_type,
};
use crate::protocol::frontend::auth::{ScramClient, ScramStep};
#[cfg(feature = "auth-gss")]
use crate::protocol::frontend::write_gss_response;
use crate::protocol::frontend::{
    reject_nul_byte_in_opts,
    startup::{PROTOCOL_VERSION_3_0, PROTOCOL_VERSION_3_2, write_ssl_request},
    write_md5_password, write_password, write_sasl_initial_response, write_sasl_response,
    write_startup,
};
use crate::reported_parameters::ReportedParameters;

use super::action::{AsyncMessage, StartupAction};
use crate::buffer_set::BufferSet;

pub use crate::consts::SERVER_CONNECTION_PHASE_MESSAGE_LENGTH;

/// Connection state during startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Initial,
    WaitingSslResponse,
    WaitingTlsHandshake,
    WaitingAuth,
    SaslInProgress,
    ScramStepPending,
    ScramStepFinished,
    WaitingServerFinal,
    OauthInProgress,
    OauthFailed,
    #[cfg(feature = "auth-gss")]
    GssStepPending,
    #[cfg(feature = "auth-gss")]
    GssStepFinished,
    #[cfg(feature = "auth-gss")]
    GssInProgress,
    WaitingAuthResult,
    WaitingReady,
    Finished,
}

/// Connection startup state machine.
pub struct ConnectionStateMachine<'a> {
    state: State,
    options: &'a Opts,
    backend_key: Option<BackendKeyData>,
    server_params: ReportedParameters,
    scram_client: Option<ScramClient>,
    scram_step: Option<ScramStep>,
    #[cfg(feature = "auth-gss")]
    gss_client: Option<GssClient>,
    #[cfg(feature = "auth-gss")]
    gss_step: Option<GssStep>,
    /// SSL response byte, set by driver after ReadByte
    ssl_response: u8,
    /// Whether the driver can perform a TLS handshake
    is_tls_compiled: bool,
    tls_server_end_point: Option<Vec<u8>>,
}

impl<'a> ConnectionStateMachine<'a> {
    /// Create a new connection state machine.
    ///
    /// `is_tls_compiled` tells whether the driver can handle [`StartupAction::TlsHandshake`].
    pub fn new(options: &'a Opts, is_tls_compiled: bool) -> Self {
        Self {
            state: State::Initial,
            options,
            backend_key: None,
            server_params: ReportedParameters::default(),
            scram_client: None,
            scram_step: None,
            #[cfg(feature = "auth-gss")]
            gss_client: None,
            #[cfg(feature = "auth-gss")]
            gss_step: None,
            ssl_response: 0,
            is_tls_compiled,
            tls_server_end_point: None,
        }
    }

    pub fn set_tls_server_end_point(&mut self, tls_server_end_point: Vec<u8>) {
        self.tls_server_end_point = Some(tls_server_end_point);
    }

    /// Get the backend key data (for cancellation).
    pub fn backend_key(&self) -> Option<&BackendKeyData> {
        self.backend_key.as_ref()
    }

    /// Take server parameters.
    pub fn take_server_params(&mut self) -> ReportedParameters {
        std::mem::take(&mut self.server_params)
    }

    /// Set the SSL response byte (called by driver after ReadByte).
    pub fn set_ssl_response(&mut self, response: u8) {
        self.ssl_response = response;
    }

    fn handle_initial(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let is_tls_supported = self.is_tls_compiled && self.options.socket.is_none();
        match (is_tls_supported, self.options.tls_mode.requires_tls()) {
            (true, _) => {
                write_ssl_request(&mut buffer_set.write_buffer.bytes);
                self.state = State::WaitingSslResponse;
                Ok(StartupAction::ReadByte)
            }
            (false, true) => Err(Error::InvalidOpts(
                "TLS requested but the TLS feature is not enabled or Opts::socket is set".into(),
            )),
            (false, false) => {
                self.write_startup_message(&mut buffer_set.write_buffer.bytes)?;
                self.state = State::WaitingAuth;
                Ok(StartupAction::ReadMessage)
            }
        }
    }

    fn handle_ssl_response(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        match self.ssl_response {
            b'S' => match buffer_set.has_unread() {
                true => Err(Error::ProtocolBug(
                    "Received unencrypted data after the SSL response".into(),
                )),
                false => {
                    self.state = State::WaitingTlsHandshake;
                    Ok(StartupAction::TlsHandshake)
                }
            },
            b'N' => {
                if self.options.tls_mode.requires_tls() {
                    return Err(Error::Tls(TlsError::NotOffered));
                }
                // SSL not supported, continue with plain connection
                self.write_startup_message(&mut buffer_set.write_buffer.bytes)?;
                self.state = State::WaitingAuth;
                Ok(StartupAction::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected SSL response: {}",
                self.ssl_response
            ))),
        }
    }

    fn handle_tls_handshake_complete(
        &mut self,
        buffer_set: &mut BufferSet,
    ) -> Result<StartupAction> {
        self.write_startup_message(&mut buffer_set.write_buffer.bytes)?;
        self.state = State::WaitingAuth;
        Ok(StartupAction::ReadMessage)
    }

    fn write_startup_message(&self, write_buffer: &mut Vec<u8>) -> Result<()> {
        for (name, _) in &self.options.server_params {
            if name.is_empty() {
                return Err(Error::InvalidOpts(
                    "Empty parameter name in Opts::server_params".into(),
                ));
            }
            reject_nul_byte_in_opts(name, "a parameter name in Opts::server_params")?;
        }

        let params = [
            ("user", self.options.user.as_str()),
            ("client_encoding", "UTF8"),
        ]
        .into_iter()
        .chain(
            self.options
                .database
                .as_deref()
                .map(|database| ("database", database)),
        )
        .chain(
            self.options
                .application_name
                .as_deref()
                .map(|application_name| ("application_name", application_name)),
        )
        .chain(
            self.options
                .server_params
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        write_startup(write_buffer, params)
    }

    fn required_password(&self) -> Result<Cow<'_, [u8]>> {
        self.options
            .get_password()
            .map_err(|error| {
                Error::ClientSideAuth(ClientSideAuthError::CredentialCallback(Box::new(error)))
            })?
            .ok_or(Error::ClientSideAuth(
                ClientSideAuthError::CredentialNotProvided("Password"),
            ))
    }

    fn start_scram(
        &mut self,
        mechanism: &str,
        scram: ScramClient,
        buffer_set: &mut BufferSet,
    ) -> Result<StartupAction> {
        write_sasl_initial_response(
            &mut buffer_set.write_buffer.bytes,
            mechanism,
            scram.client_first_message().as_bytes(),
        )?;

        self.scram_client = Some(scram);
        self.state = State::SaslInProgress;
        Ok(StartupAction::ReadMessage)
    }

    fn handle_auth_message(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;

        if type_byte == msg_type::NEGOTIATE_PROTOCOL_VERSION {
            let sent_option_count = self
                .options
                .server_params
                .iter()
                .filter(|(name, _)| name.starts_with("_pq_."))
                .count();
            let negotiate =
                NegotiateProtocolVersion::parse(buffer_set.payload(), sent_option_count)?;
            if !matches!(
                negotiate.newest_version,
                PROTOCOL_VERSION_3_0 | PROTOCOL_VERSION_3_2
            ) {
                return Err(Error::IncompatibleServer(format!(
                    "Server offered protocol version {}.{}; only 3.0 and 3.2 are supported",
                    negotiate.newest_version >> 16,
                    negotiate.newest_version & 0xFFFF
                )));
            }
            if !negotiate.unrecognized_options.is_empty() {
                return Err(Error::IncompatibleServer(format!(
                    "Server rejected protocol options: {:?}",
                    negotiate.unrecognized_options
                )));
            }
            self.state = State::WaitingAuth;
            return Ok(StartupAction::ReadMessage);
        }

        if type_byte != msg_type::AUTHENTICATION {
            return Err(Error::ProtocolBug(format!(
                "Expected Authentication message, got '{}'",
                type_byte as char
            )));
        }

        let auth = AuthenticationMessage::parse(buffer_set.payload())?;

        if self.options.tls_mode.requires_channel_binding()
            && !matches!(auth, AuthenticationMessage::Sasl { .. })
        {
            return Err(Error::Tls(TlsError::ChannelBindingUnavailable(format!(
                "Channel binding is required but the server requested {:?}",
                auth
            ))));
        }

        match auth {
            AuthenticationMessage::Ok => {
                self.state = State::WaitingReady;
                Ok(StartupAction::ReadMessage)
            }
            AuthenticationMessage::CleartextPassword => {
                let password = self.required_password()?;

                write_password(&mut buffer_set.write_buffer.bytes, &password)?;
                self.state = State::WaitingAuthResult;
                Ok(StartupAction::ReadMessage)
            }
            AuthenticationMessage::Md5Password { salt } => {
                let password = self.required_password()?;

                write_md5_password(
                    &mut buffer_set.write_buffer.bytes,
                    self.options.user.as_bytes(),
                    &password,
                    &salt,
                )?;
                self.state = State::WaitingAuthResult;
                Ok(StartupAction::ReadMessage)
            }
            AuthenticationMessage::Sasl { mechanisms } => {
                if let Some(channel_binding_data) = &self.tls_server_end_point
                    && mechanisms.contains(&"SCRAM-SHA-256-PLUS")
                {
                    let password = self.required_password()?;
                    let scram =
                        ScramClient::new_with_channel_binding(&password, channel_binding_data);
                    return self.start_scram("SCRAM-SHA-256-PLUS", scram, buffer_set);
                }

                if self.options.tls_mode.requires_channel_binding() {
                    return Err(Error::Tls(TlsError::ChannelBindingUnavailable(
                        if mechanisms.contains(&"SCRAM-SHA-256-PLUS") {
                            "Channel binding is required but tls-server-end-point is undefined for the server certificate".into()
                        } else {
                            format!(
                                "Channel binding is required but the server does not offer SCRAM-SHA-256-PLUS. Server offers: {:?}",
                                mechanisms
                            )
                        },
                    )));
                }

                if mechanisms.contains(&"SCRAM-SHA-256") {
                    let password = self.required_password()?;
                    let scram = if self.tls_server_end_point.is_some() {
                        ScramClient::new_with_unadvertised_channel_binding(&password)
                    } else {
                        ScramClient::new(&password)
                    };
                    return self.start_scram("SCRAM-SHA-256", scram, buffer_set);
                }

                if mechanisms.contains(&"OAUTHBEARER") {
                    let initial_response = match &self.options.oauth_bearer_token_fn {
                        Some(oauth_bearer_token_fn) => {
                            let token = oauth_bearer_token_fn().map_err(|error| {
                                Error::ClientSideAuth(ClientSideAuthError::CredentialCallback(
                                    Box::new(error),
                                ))
                            })?;
                            if memchr::memchr(0x01, token.as_bytes()).is_some() {
                                return Err(Error::InvalidOpts(
                                    "0x01 byte in OAuth bearer token".into(),
                                ));
                            }
                            format!("n,,\x01auth=Bearer {token}\x01\x01")
                        }
                        None if self.options.oauth_discovery_fn.is_some() => {
                            "n,,\x01auth=\x01\x01".to_string()
                        }
                        None => {
                            return Err(Error::ClientSideAuth(
                                ClientSideAuthError::CredentialNotProvided("OAuth bearer token"),
                            ));
                        }
                    };

                    write_sasl_initial_response(
                        &mut buffer_set.write_buffer.bytes,
                        "OAUTHBEARER",
                        initial_response.as_bytes(),
                    )?;
                    self.state = State::OauthInProgress;
                    return Ok(StartupAction::ReadMessage);
                }

                Err(Error::IncompatibleServer(format!(
                    "No supported SASL mechanism. Server offers: {:?}",
                    mechanisms
                )))
            }
            #[cfg(feature = "auth-gss")]
            AuthenticationMessage::Gss => {
                let gss = GssClient::for_gss_request(self.gss_target_host()?)?;
                Ok(self.request_gss_step(gss, None))
            }
            #[cfg(feature = "auth-gss")]
            AuthenticationMessage::Sspi => {
                let gss = GssClient::for_sspi_request(self.gss_target_host()?)?;
                Ok(self.request_gss_step(gss, None))
            }
            _ => Err(Error::IncompatibleServer(format!(
                "Unsupported authentication method: {:?}",
                auth
            ))),
        }
    }

    #[cfg(feature = "auth-gss")]
    fn gss_target_host(&self) -> Result<&str> {
        if self.options.host.is_empty() {
            return Err(Error::InvalidOpts(
                "Host name required for GSS authentication".into(),
            ));
        }
        Ok(&self.options.host)
    }

    #[cfg(feature = "auth-gss")]
    fn request_gss_step(&mut self, gss: GssClient, server_token: Option<Vec<u8>>) -> StartupAction {
        self.gss_step = Some(GssStep::new(gss, server_token));
        self.state = State::GssStepPending;
        StartupAction::GssStep
    }

    #[cfg(feature = "auth-gss")]
    pub(crate) fn take_gss_step(&mut self) -> Result<GssStep> {
        if self.state != State::GssStepPending {
            return Err(Error::ProtocolBug("No GSS step is pending".into()));
        }
        self.gss_step
            .take()
            .ok_or_else(|| Error::ProtocolBug("GSS step already taken".into()))
    }

    #[cfg(feature = "auth-gss")]
    pub(crate) fn finish_gss_step(&mut self, gss_step: GssStep) {
        self.gss_step = Some(gss_step);
        self.state = State::GssStepFinished;
    }

    #[cfg(feature = "auth-gss")]
    fn handle_gss_step_finished(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let GssStep {
            client, response, ..
        } = self
            .gss_step
            .take()
            .ok_or_else(|| Error::ProtocolBug("GSS step not finished".into()))?;
        let complete = client.is_complete();
        self.gss_client = Some(client);

        match response {
            Some(token) => {
                write_gss_response(&mut buffer_set.write_buffer.bytes, &token)?;
                self.state = State::GssInProgress;
                Ok(StartupAction::ReadMessage)
            }
            None if complete => {
                self.state = State::GssInProgress;
                Ok(StartupAction::ReadMessage)
            }
            None => Err(Error::ClientSideAuth(ClientSideAuthError::Gss(
                "GSS context is incomplete but produced no token".into(),
            ))),
        }
    }

    #[cfg(feature = "auth-gss")]
    fn handle_gss_message(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::AUTHENTICATION {
            return Err(Error::ProtocolBug(format!(
                "Expected Authentication message, got '{}'",
                type_byte as char
            )));
        }

        let auth = AuthenticationMessage::parse(buffer_set.payload())?;

        match auth {
            AuthenticationMessage::Ok => {
                let complete = self.gss_client.as_ref().is_some_and(GssClient::is_complete);
                if !complete {
                    return Err(Error::ProtocolBug(
                        "Server accepted authentication before the GSS context was established"
                            .into(),
                    ));
                }
                self.state = State::WaitingReady;
                Ok(StartupAction::ReadMessage)
            }
            AuthenticationMessage::GssContinue { data } => {
                let gss = self
                    .gss_client
                    .take()
                    .ok_or_else(|| Error::ProtocolBug("GSS client not initialized".into()))?;
                Ok(self.request_gss_step(gss, Some(data.to_vec())))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected GSS message: {:?}",
                auth
            ))),
        }
    }

    fn handle_oauth_message(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::AUTHENTICATION {
            return Err(Error::ProtocolBug(format!(
                "Expected Authentication message, got '{}'",
                type_byte as char
            )));
        }

        let auth = AuthenticationMessage::parse(buffer_set.payload())?;

        match auth {
            AuthenticationMessage::Ok => {
                self.state = State::WaitingReady;
                Ok(StartupAction::ReadMessage)
            }
            AuthenticationMessage::SaslContinue { data } => {
                let error_json = simdutf8::compat::from_utf8(data)
                    .map_err(|e| Error::ProtocolBug(format!("Invalid OAUTHBEARER error: {}", e)))?;

                if let Some(oauth_discovery_fn) = &self.options.oauth_discovery_fn {
                    oauth_discovery_fn(error_json);
                }

                write_sasl_response(&mut buffer_set.write_buffer.bytes, b"\x01")?;
                self.state = State::OauthFailed;
                Ok(StartupAction::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected OAUTHBEARER message: {:?}",
                auth
            ))),
        }
    }

    pub fn take_scram_step(&mut self) -> Result<ScramStep> {
        if self.state != State::ScramStepPending {
            return Err(Error::ProtocolBug("No SCRAM step is pending".into()));
        }
        self.scram_step
            .take()
            .ok_or_else(|| Error::ProtocolBug("SCRAM step already taken".into()))
    }

    pub fn finish_scram_step(&mut self, scram_step: ScramStep) {
        self.scram_step = Some(scram_step);
        self.state = State::ScramStepFinished;
    }

    fn handle_scram_step_finished(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let (client, client_final) = self
            .scram_step
            .take()
            .ok_or_else(|| Error::ProtocolBug("SCRAM step not finished".into()))?
            .into_client_and_client_final();
        let client_final = client_final.ok_or_else(|| {
            Error::ProtocolBug("SCRAM step finished without a client-final-message".into())
        })?;
        self.scram_client = Some(client);

        write_sasl_response(&mut buffer_set.write_buffer.bytes, client_final.as_bytes())?;
        self.state = State::WaitingServerFinal;
        Ok(StartupAction::ReadMessage)
    }

    fn handle_sasl_message(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::AUTHENTICATION {
            return Err(Error::ProtocolBug(format!(
                "Expected Authentication message, got '{}'",
                type_byte as char
            )));
        }

        let auth = AuthenticationMessage::parse(buffer_set.payload())?;

        match (self.state, auth) {
            (State::SaslInProgress, AuthenticationMessage::SaslContinue { data }) => {
                let server_first = simdutf8::compat::from_utf8(data).map_err(|e| {
                    Error::ProtocolBug(format!("Invalid server-first-message: {}", e))
                })?;

                let scram = self
                    .scram_client
                    .take()
                    .ok_or_else(|| Error::ProtocolBug("SCRAM client not initialized".into()))?;

                self.scram_step = Some(ScramStep::new(scram, server_first.to_owned()));
                self.state = State::ScramStepPending;
                Ok(StartupAction::ScramStep)
            }
            (State::WaitingServerFinal, AuthenticationMessage::SaslFinal { data }) => {
                let scram = self
                    .scram_client
                    .as_ref()
                    .ok_or_else(|| Error::ProtocolBug("SCRAM client not initialized".into()))?;

                let server_final = simdutf8::compat::from_utf8(data).map_err(|e| {
                    Error::ProtocolBug(format!("Invalid server-final-message: {}", e))
                })?;

                scram.verify_server_final(server_final)?;

                self.state = State::WaitingAuthResult;
                Ok(StartupAction::ReadMessage)
            }
            (_, unexpected) => Err(Error::ProtocolBug(format!(
                "Unexpected SASL message: {:?}",
                unexpected
            ))),
        }
    }

    fn handle_auth_result(&mut self, buffer_set: &BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::AUTHENTICATION {
            return Err(Error::ProtocolBug(format!(
                "Expected AuthenticationOk, got '{}'",
                type_byte as char
            )));
        }

        let auth = AuthenticationMessage::parse(buffer_set.payload())?;

        match auth {
            AuthenticationMessage::Ok => {
                self.state = State::WaitingReady;
                Ok(StartupAction::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected auth result: {:?}",
                auth
            ))),
        }
    }

    fn handle_ready_message(&mut self, buffer_set: &BufferSet) -> Result<StartupAction> {
        let type_byte = buffer_set.type_byte;
        let payload = buffer_set.payload();

        match type_byte {
            msg_type::BACKEND_KEY_DATA => {
                let key = BackendKeyData::parse(payload)?;
                self.backend_key = Some(key);
                Ok(StartupAction::ReadMessage)
            }
            msg_type::PARAMETER_STATUS => {
                let param = ParameterStatus::parse(payload)?;
                self.server_params.set(param.name, param.value)?;
                Ok(StartupAction::ReadMessage)
            }
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(payload)?;
                let transaction_status = ready.transaction_status()?;
                self.state = State::Finished;
                Ok(StartupAction::ReadyForQuery(transaction_status))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message during startup: '{}'",
                type_byte as char
            ))),
        }
    }
}

impl ConnectionStateMachine<'_> {
    pub fn step(&mut self, buffer_set: &mut BufferSet) -> Result<StartupAction> {
        // Handle states that don't need to read buffer_set
        match self.state {
            State::Initial => return self.handle_initial(buffer_set),
            State::WaitingSslResponse => return self.handle_ssl_response(buffer_set),
            State::WaitingTlsHandshake => return self.handle_tls_handshake_complete(buffer_set),
            State::ScramStepPending => {
                return Err(Error::ProtocolBug(
                    "step() called before the SCRAM step finished".into(),
                ));
            }
            State::ScramStepFinished => return self.handle_scram_step_finished(buffer_set),
            #[cfg(feature = "auth-gss")]
            State::GssStepPending => {
                return Err(Error::ProtocolBug(
                    "step() called before the GSS step finished".into(),
                ));
            }
            #[cfg(feature = "auth-gss")]
            State::GssStepFinished => return self.handle_gss_step_finished(buffer_set),
            _ => {}
        }

        let type_byte = buffer_set.type_byte;

        // Handle async messages that can arrive at any time
        // Note: PARAMETER_STATUS during WaitingReady is part of normal startup, not async
        if RawMessage::is_async_type(type_byte)
            && !(self.state == State::WaitingReady && type_byte == msg_type::PARAMETER_STATUS)
        {
            let msg = RawMessage::new(type_byte, buffer_set.payload());
            AsyncMessage::parse(&msg)?;
            return Ok(StartupAction::ReadMessage);
        }

        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?;
            return Err(error.into_error());
        }

        match self.state {
            State::WaitingAuth => self.handle_auth_message(buffer_set),
            State::SaslInProgress | State::WaitingServerFinal => {
                self.handle_sasl_message(buffer_set)
            }
            State::OauthInProgress => self.handle_oauth_message(buffer_set),
            State::OauthFailed => Err(Error::ProtocolBug(format!(
                "Expected ErrorResponse after OAUTHBEARER failure, got '{}'",
                type_byte as char
            ))),
            #[cfg(feature = "auth-gss")]
            State::GssInProgress => self.handle_gss_message(buffer_set),
            State::WaitingAuthResult => self.handle_auth_result(buffer_set),
            State::WaitingReady => self.handle_ready_message(buffer_set),
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opts::TlsMode;
    use crate::protocol::frontend::auth::md5_password;
    use crate::protocol::types::TransactionStatus;
    use std::sync::Arc;

    fn negotiate_message(newest_version: i32, options: &[&str]) -> Vec<u8> {
        let mut payload = newest_version.to_be_bytes().to_vec();
        payload.extend_from_slice(&(options.len() as i32).to_be_bytes());
        for option in options {
            payload.extend_from_slice(option.as_bytes());
            payload.push(0);
        }
        payload
    }

    fn opts_with_params(params: &[(&str, &str)]) -> Opts {
        Opts {
            server_params: params
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            ..Opts::default()
        }
    }

    fn step_negotiate(newest_version: i32, options: &[&str]) -> Result<StartupAction> {
        let opts = Opts::default();
        let mut machine = auth_machine(&opts);
        feed(
            &mut machine,
            &mut BufferSet::new(),
            msg_type::NEGOTIATE_PROTOCOL_VERSION,
            &negotiate_message(newest_version, options),
        )
    }

    #[test]
    fn negotiate_accepts_3_0() {
        assert!(matches!(
            step_negotiate(PROTOCOL_VERSION_3_0, &[]),
            Ok(StartupAction::ReadMessage)
        ));
    }

    #[test]
    fn negotiate_rejects_3_1() {
        let err = step_negotiate(0x0003_0001, &[]).unwrap_err();
        assert!(err.to_string().contains("3.1"), "{err}");
    }

    #[test]
    fn negotiate_rejects_other_major() {
        let err = step_negotiate(0x0002_0000, &[]).unwrap_err();
        assert!(err.to_string().contains("2.0"), "{err}");
    }

    #[test]
    fn negotiate_rejects_unrecognized_options() {
        for sent in [
            &[("_pq_.unknown", "on")][..],
            &[("search_path", "public"), ("_pq_.unknown", "on")],
            &[("_pq_.other", "1"), ("_pq_.unknown", "on")],
        ] {
            let options = opts_with_params(sent);
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::NEGOTIATE_PROTOCOL_VERSION,
                &negotiate_message(PROTOCOL_VERSION_3_0, &["_pq_.unknown"]),
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::IncompatibleServer(message) if message.starts_with("Server rejected protocol options") && message.contains("_pq_.unknown")),
                "{sent:?}: {err}"
            );
        }
    }

    #[test]
    fn negotiate_rejects_option_count_above_sent_options() {
        for (sent, options) in [
            (&[][..], &["_pq_.unknown"][..]),
            (&[("search_path", "public")], &["_pq_.unknown"]),
            (
                &[
                    ("search_path", "public"),
                    ("pq_.almost", "1"),
                    ("x_pq_.y", "1"),
                ],
                &["_pq_.unknown"],
            ),
            (&[("_pq_.a", "1")], &["_pq_.a", "_pq_.b"]),
        ] {
            let opts = opts_with_params(sent);
            let mut machine = auth_machine(&opts);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::NEGOTIATE_PROTOCOL_VERSION,
                &negotiate_message(PROTOCOL_VERSION_3_0, options),
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::ProtocolBug(message) if message.starts_with("NegotiateProtocolVersion: server rejected")),
                "{sent:?} {options:?}: {err}"
            );
        }
    }

    #[test]
    fn negotiate_rejects_u32_max_option_count() {
        let mut payload = PROTOCOL_VERSION_3_0.to_be_bytes().to_vec();
        payload.extend_from_slice(&u32::MAX.to_be_bytes());
        let options = opts_with_params(&[("_pq_.a", "1"), ("_pq_.b", "2")]);
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::NEGOTIATE_PROTOCOL_VERSION,
            &payload,
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::ProtocolBug(message) if message.starts_with("NegotiateProtocolVersion: server rejected")),
            "{err}"
        );
    }

    #[test]
    fn negotiate_without_rejected_options_continues_to_authentication() {
        for version in [PROTOCOL_VERSION_3_0, PROTOCOL_VERSION_3_2] {
            let options = opts_with_params(&[("search_path", "public"), ("_pq_.a", "1")]);
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            assert!(matches!(
                feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::NEGOTIATE_PROTOCOL_VERSION,
                    &negotiate_message(version, &[]),
                ),
                Ok(StartupAction::ReadMessage)
            ));
            assert_eq!(machine.state, State::WaitingAuth);
            assert!(matches!(
                feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &auth_payload(0, &[]),
                ),
                Ok(StartupAction::ReadMessage)
            ));
            assert_eq!(machine.state, State::WaitingReady);
        }
    }

    const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xD2, 0x16, 0x2F];

    #[test]
    fn initial_step_sends_ssl_request_when_tls_compiled() {
        for tls_mode in TlsMode::ALL {
            let options = Opts {
                tls_mode,
                ..Opts::default()
            };
            let mut machine = ConnectionStateMachine::new(&options, true);
            let mut buffer_set = BufferSet::new();
            let action = machine.step(&mut buffer_set);
            assert!(
                matches!(action, Ok(StartupAction::ReadByte)),
                "{tls_mode:?}"
            );
            assert_eq!(buffer_set.write_buffer.bytes, SSL_REQUEST, "{tls_mode:?}");
            assert_eq!(machine.state, State::WaitingSslResponse, "{tls_mode:?}");
        }
    }

    #[test]
    fn initial_step_without_tls_compiled_allows_only_insecure() {
        assert_initial_step_allows_only_insecure(false, None);
    }

    #[test]
    fn initial_step_with_unix_socket_allows_only_insecure() {
        for is_tls_compiled in [false, true] {
            assert_initial_step_allows_only_insecure(
                is_tls_compiled,
                Some("/tmp/.s.PGSQL.5432".into()),
            );
        }
    }

    fn assert_initial_step_allows_only_insecure(is_tls_compiled: bool, socket: Option<String>) {
        for tls_mode in TlsMode::ALL {
            let options = Opts {
                user: "alice".into(),
                socket: socket.clone(),
                tls_mode,
                ..Opts::default()
            };
            let mut machine = ConnectionStateMachine::new(&options, is_tls_compiled);
            let mut buffer_set = BufferSet::new();
            let result = machine.step(&mut buffer_set);
            if tls_mode == TlsMode::Insecure {
                assert!(
                    matches!(result, Ok(StartupAction::ReadMessage)),
                    "{tls_mode:?}"
                );
                assert_eq!(machine.state, State::WaitingAuth);
                assert_ne!(buffer_set.write_buffer.bytes[..], SSL_REQUEST);
                assert!(
                    buffer_set
                        .write_buffer
                        .bytes
                        .windows(b"user\0alice\0".len())
                        .any(|window| window == b"user\0alice\0")
                );
            } else {
                let err = result.unwrap_err();
                assert!(matches!(err, Error::InvalidOpts(_)), "{tls_mode:?}: {err}");
                assert_eq!(machine.state, State::Initial, "{tls_mode:?}");
                assert!(buffer_set.write_buffer.bytes.is_empty(), "{tls_mode:?}");
            }
        }
    }

    fn initial_startup_message(options: &Opts) -> Vec<u8> {
        let mut machine = ConnectionStateMachine::new(options, false);
        let mut buffer_set = BufferSet::new();
        assert!(matches!(
            machine.step(&mut buffer_set),
            Ok(StartupAction::ReadMessage)
        ));
        assert_eq!(machine.state, State::WaitingAuth);
        buffer_set.write_buffer.bytes
    }

    #[test]
    fn initial_step_writes_startup_message_bytes() {
        let options = Opts {
            user: "alice".into(),
            database: Some("shop".into()),
            application_name: Some("app".into()),
            server_params: vec![("search_path".into(), "public".into())],
            tls_mode: TlsMode::Insecure,
            ..Opts::default()
        };
        let body: &[u8] = b"user\0alice\0client_encoding\0UTF8\0database\0shop\0application_name\0app\0search_path\0public\0\0";
        let mut expected = ((8 + body.len()) as i32).to_be_bytes().to_vec();
        expected.extend_from_slice(&196610_i32.to_be_bytes());
        expected.extend_from_slice(body);
        assert_eq!(initial_startup_message(&options), expected);
    }

    fn ssl_response_opts(tls_mode: TlsMode) -> Opts {
        Opts {
            user: "alice".into(),
            tls_mode,
            ..Opts::default()
        }
    }

    fn ssl_response_machine(options: &Opts) -> (ConnectionStateMachine<'_>, BufferSet) {
        let mut machine = ConnectionStateMachine::new(options, true);
        let mut buffer_set = BufferSet::new();
        assert!(matches!(
            machine.step(&mut buffer_set),
            Ok(StartupAction::ReadByte)
        ));
        (machine, buffer_set)
    }

    fn is_empty_parameter_name_error(err: &Error) -> bool {
        matches!(err, Error::InvalidOpts(message) if message == "Empty parameter name in Opts::server_params")
    }

    #[test]
    fn initial_step_rejects_empty_parameter_name() {
        for server_params in [
            vec![("".into(), "x".into())],
            vec![
                ("search_path".into(), "public".into()),
                ("".into(), "".into()),
            ],
        ] {
            let options = Opts {
                user: "alice".into(),
                server_params,
                tls_mode: TlsMode::Insecure,
                ..Opts::default()
            };
            let mut machine = ConnectionStateMachine::new(&options, false);
            let mut buffer_set = BufferSet::new();
            let err = machine.step(&mut buffer_set).unwrap_err();
            assert!(is_empty_parameter_name_error(&err), "{err}");
            assert!(buffer_set.write_buffer.bytes.is_empty());
            assert_eq!(machine.state, State::Initial);
        }
    }

    #[test]
    fn initial_step_rejects_nul_byte() {
        let base = Opts {
            user: "alice".into(),
            database: Some("shop".into()),
            application_name: Some("app".into()),
            server_params: vec![("search_path".into(), "public".into())],
            tls_mode: TlsMode::Insecure,
            ..Opts::default()
        };
        for (options, expected) in [
            (
                Opts {
                    user: "al\0ice".into(),
                    ..base.clone()
                },
                r#"NUL byte in the value of startup parameter "user""#,
            ),
            (
                Opts {
                    database: Some("sh\0op".into()),
                    ..base.clone()
                },
                r#"NUL byte in the value of startup parameter "database""#,
            ),
            (
                Opts {
                    application_name: Some("\0".into()),
                    ..base.clone()
                },
                r#"NUL byte in the value of startup parameter "application_name""#,
            ),
            (
                Opts {
                    server_params: vec![
                        ("search_path".into(), "public".into()),
                        ("search\0path".into(), "x".into()),
                    ],
                    ..base.clone()
                },
                "NUL byte in a parameter name in Opts::server_params",
            ),
            (
                Opts {
                    server_params: vec![("search_path".into(), "pub\0lic".into())],
                    ..base.clone()
                },
                r#"NUL byte in the value of startup parameter "search_path""#,
            ),
        ] {
            let mut machine = ConnectionStateMachine::new(&options, false);
            let mut buffer_set = BufferSet::new();
            let err = machine.step(&mut buffer_set).unwrap_err();
            assert!(
                matches!(&err, Error::InvalidOpts(message) if message == expected),
                "{expected}: {err}"
            );
            assert!(buffer_set.write_buffer.bytes.is_empty(), "{expected}");
            assert_eq!(machine.state, State::Initial, "{expected}");
        }
        assert!(!initial_startup_message(&base).is_empty());
    }

    #[test]
    fn initial_step_accepts_empty_parameter_value() {
        let options = Opts {
            user: "alice".into(),
            server_params: vec![("search_path".into(), "".into())],
            tls_mode: TlsMode::Insecure,
            ..Opts::default()
        };
        let body: &[u8] = b"user\0alice\0client_encoding\0UTF8\0search_path\0\0\0";
        let mut expected = ((8 + body.len()) as i32).to_be_bytes().to_vec();
        expected.extend_from_slice(&196610_i32.to_be_bytes());
        expected.extend_from_slice(body);
        assert_eq!(initial_startup_message(&options), expected);
    }

    #[test]
    fn ssl_response_refused_rejects_empty_parameter_name() {
        let options = Opts {
            user: "alice".into(),
            server_params: vec![("".into(), "x".into())],
            tls_mode: TlsMode::Insecure,
            ..Opts::default()
        };
        let (mut machine, mut buffer_set) = ssl_response_machine(&options);
        assert_eq!(buffer_set.write_buffer.bytes, SSL_REQUEST);
        buffer_set.write_buffer.clear();
        machine.set_ssl_response(b'N');
        let err = machine.step(&mut buffer_set).unwrap_err();
        assert!(is_empty_parameter_name_error(&err), "{err}");
        assert!(buffer_set.write_buffer.bytes.is_empty());
        assert_eq!(machine.state, State::WaitingSslResponse);
    }

    #[test]
    fn tls_handshake_complete_rejects_empty_parameter_name() {
        for tls_mode in TlsMode::ALL {
            let options = Opts {
                user: "alice".into(),
                server_params: vec![("".into(), "x".into())],
                tls_mode,
                ..Opts::default()
            };
            let (mut machine, mut buffer_set) = ssl_response_machine(&options);
            buffer_set.write_buffer.clear();
            machine.set_ssl_response(b'S');
            assert!(matches!(
                machine.step(&mut buffer_set),
                Ok(StartupAction::TlsHandshake)
            ));
            let err = machine.step(&mut buffer_set).unwrap_err();
            assert!(is_empty_parameter_name_error(&err), "{tls_mode:?}: {err}");
            assert!(buffer_set.write_buffer.bytes.is_empty(), "{tls_mode:?}");
            assert_eq!(machine.state, State::WaitingTlsHandshake, "{tls_mode:?}");
        }
    }

    #[test]
    fn ssl_response_refused_accepts_empty_parameter_value() {
        let options = Opts {
            user: "alice".into(),
            server_params: vec![("search_path".into(), "".into())],
            tls_mode: TlsMode::Insecure,
            ..Opts::default()
        };
        let (mut machine, mut buffer_set) = ssl_response_machine(&options);
        buffer_set.write_buffer.clear();
        machine.set_ssl_response(b'N');
        assert!(matches!(
            machine.step(&mut buffer_set),
            Ok(StartupAction::ReadMessage)
        ));
        assert_eq!(
            buffer_set.write_buffer.bytes,
            initial_startup_message(&options)
        );
        assert_eq!(machine.state, State::WaitingAuth);
    }

    #[test]
    fn ssl_response_refused_allows_only_insecure() {
        for tls_mode in TlsMode::ALL {
            let options = ssl_response_opts(tls_mode);
            let (mut machine, mut buffer_set) = ssl_response_machine(&options);
            buffer_set.write_buffer.clear();
            machine.set_ssl_response(b'N');
            let result = machine.step(&mut buffer_set);
            if tls_mode == TlsMode::Insecure {
                assert!(
                    matches!(result, Ok(StartupAction::ReadMessage)),
                    "{tls_mode:?}"
                );
                assert_eq!(machine.state, State::WaitingAuth);
                assert_ne!(buffer_set.write_buffer.bytes[..], SSL_REQUEST);
                assert!(
                    buffer_set
                        .write_buffer
                        .bytes
                        .windows(b"user\0alice\0".len())
                        .any(|window| window == b"user\0alice\0")
                );
                assert_eq!(machine.state, State::WaitingAuth);
            } else {
                let err = result.unwrap_err();
                assert!(
                    matches!(err, Error::Tls(TlsError::NotOffered)),
                    "{tls_mode:?}: {err}"
                );
                assert_eq!(machine.state, State::WaitingSslResponse, "{tls_mode:?}");
            }
        }
    }

    #[test]
    fn ssl_response_accepted_starts_tls_handshake_for_every_tls_mode() {
        for tls_mode in TlsMode::ALL {
            let options = ssl_response_opts(tls_mode);
            let (mut machine, mut buffer_set) = ssl_response_machine(&options);
            buffer_set.write_buffer.clear();
            machine.set_ssl_response(b'S');
            assert!(
                matches!(
                    machine.step(&mut buffer_set),
                    Ok(StartupAction::TlsHandshake)
                ),
                "{tls_mode:?}"
            );
            assert_eq!(machine.state, State::WaitingTlsHandshake);
            assert!(matches!(
                machine.step(&mut buffer_set),
                Ok(StartupAction::ReadMessage)
            ));
            assert_eq!(machine.state, State::WaitingAuth);
        }
    }

    #[test]
    fn ssl_response_unexpected_byte_is_library_bug_for_every_tls_mode() {
        for tls_mode in TlsMode::ALL {
            for response in [0, b'E', b's', b'n'] {
                let options = ssl_response_opts(tls_mode);
                let (mut machine, mut buffer_set) = ssl_response_machine(&options);
                buffer_set.write_buffer.clear();
                machine.set_ssl_response(response);
                let err = machine.step(&mut buffer_set).unwrap_err();
                assert!(
                    matches!(err, Error::ProtocolBug(_)),
                    "{tls_mode:?} {response}: {err}"
                );
            }
        }
    }

    fn auth_machine(options: &Opts) -> ConnectionStateMachine<'_> {
        let mut machine = ConnectionStateMachine::new(options, false);
        machine.state = State::WaitingAuth;
        machine
    }

    fn feed(
        machine: &mut ConnectionStateMachine,
        buffer_set: &mut BufferSet,
        type_byte: u8,
        payload: &[u8],
    ) -> Result<StartupAction> {
        buffer_set.write_buffer.clear();
        buffer_set.receive(type_byte, payload);
        buffer_set.next_message(None)?;
        machine.step(buffer_set)
    }

    fn feed_server_first(
        machine: &mut ConnectionStateMachine,
        buffer_set: &mut BufferSet,
        server_first: &str,
    ) -> Result<StartupAction> {
        let action = feed(
            machine,
            buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(11, server_first.as_bytes()),
        )?;
        if !matches!(action, StartupAction::ScramStep) {
            return Ok(action);
        }
        let scram_step = machine.take_scram_step()?.run()?;
        machine.finish_scram_step(scram_step);
        buffer_set.write_buffer.clear();
        machine.step(buffer_set)
    }

    fn auth_payload(code: i32, data: &[u8]) -> Vec<u8> {
        let mut payload = code.to_be_bytes().to_vec();
        payload.extend_from_slice(data);
        payload
    }

    fn sasl_payload(mechanisms: &[&str]) -> Vec<u8> {
        let mut data = Vec::new();
        for mechanism in mechanisms {
            data.extend_from_slice(mechanism.as_bytes());
            data.push(0);
        }
        data.push(0);
        auth_payload(10, &data)
    }

    fn password_message(body: &[u8]) -> Vec<u8> {
        let mut message = vec![b'p'];
        message.extend_from_slice(&(body.len() as i32 + 4).to_be_bytes());
        message.extend_from_slice(body);
        message
    }

    #[test]
    fn sasl_rejects_unsupported_mechanisms() {
        for mechanisms in [
            &[][..],
            &["SCRAM-SHA-256-PLUS"],
            &["oauthbearer", "scram-sha-256"],
            &["PLAIN"],
        ] {
            let options = Opts {
                password: Some("secret".into()),
                ..Opts::default()
            };
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(mechanisms),
            )
            .unwrap_err();
            assert!(matches!(err, Error::IncompatibleServer(_)), "{err}");
            assert!(
                err.to_string().contains("No supported SASL mechanism"),
                "{err}"
            );
        }
    }

    #[test]
    fn password_fn_used_for_cleartext() {
        let options = Opts {
            password_fn: Some(Arc::new(|| Ok("from-fn".into()))),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(
            buffer_set.write_buffer.bytes,
            password_message(b"from-fn\0")
        );
        assert_eq!(machine.state, State::WaitingAuthResult);

        let ok_action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(0, &[]),
        );
        assert!(matches!(ok_action, Ok(StartupAction::ReadMessage)));
        assert_eq!(machine.state, State::WaitingReady);
    }

    #[test]
    fn cleartext_rejects_nul_byte_in_password() {
        let options = Opts {
            password: Some("sec\0ret".into()),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::InvalidOpts(message) if message == "NUL byte in password"),
            "{err}"
        );
        assert!(buffer_set.write_buffer.bytes.is_empty());
        assert_eq!(machine.state, State::WaitingAuth);
    }

    #[test]
    fn password_fn_takes_precedence_over_password() {
        let options = Opts {
            user: "alice".into(),
            password: Some("static".into()),
            password_fn: Some(Arc::new(|| Ok("dynamic".into()))),
            ..Opts::default()
        };

        let mut cleartext_machine = auth_machine(&options);
        let mut cleartext_buffer_set = BufferSet::new();
        feed(
            &mut cleartext_machine,
            &mut cleartext_buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        )
        .unwrap();
        assert_eq!(
            cleartext_buffer_set.write_buffer.bytes,
            password_message(b"dynamic\0")
        );

        let salt = [0x01, 0x02, 0x03, 0x04];
        let mut md5_machine = auth_machine(&options);
        let mut md5_buffer_set = BufferSet::new();
        feed(
            &mut md5_machine,
            &mut md5_buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(5, &salt),
        )
        .unwrap();
        let mut expected = md5_password(b"alice", b"dynamic", &salt).into_bytes();
        expected.push(0);
        assert_eq!(
            md5_buffer_set.write_buffer.bytes,
            password_message(&expected)
        );
    }

    #[test]
    fn password_fn_called_once_per_request() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&calls);
        let options = Opts {
            password_fn: Some(Arc::new(move || {
                let call = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(format!("pw{call}").into_bytes())
            })),
            ..Opts::default()
        };

        let mut cleartext_machine = auth_machine(&options);
        let mut cleartext_buffer_set = BufferSet::new();
        feed(
            &mut cleartext_machine,
            &mut cleartext_buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        )
        .unwrap();
        assert_eq!(
            cleartext_buffer_set.write_buffer.bytes,
            password_message(b"pw0\0")
        );

        let mut scram_machine = auth_machine(&options);
        let mut scram_buffer_set = BufferSet::new();
        feed(
            &mut scram_machine,
            &mut scram_buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["SCRAM-SHA-256"]),
        )
        .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn password_fn_error_propagates() {
        let options = Opts {
            password: Some("static".into()),
            password_fn: Some(Arc::new(|| {
                Err(Error::Network(std::io::Error::other("vault unavailable")))
            })),
            ..Opts::default()
        };
        let payloads = [
            auth_payload(3, &[]),
            auth_payload(5, &[0, 0, 0, 0]),
            sasl_payload(&["SCRAM-SHA-256"]),
        ];
        for payload in payloads {
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &payload,
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::ClientSideAuth(ClientSideAuthError::CredentialCallback(source)) if source.to_string().contains("vault unavailable")),
                "{err}"
            );
            assert!(buffer_set.write_buffer.bytes.is_empty());
            assert!(machine.scram_client.is_none());
        }
    }

    #[test]
    fn password_fn_may_return_empty_password() {
        let options = Opts {
            password_fn: Some(Arc::new(|| Ok(Vec::new()))),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        )
        .unwrap();
        assert_eq!(buffer_set.write_buffer.bytes, password_message(b"\0"));
    }

    #[test]
    fn password_used_without_password_fn() {
        let options = Opts {
            password: Some("static".into()),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(3, &[]),
        )
        .unwrap();
        assert_eq!(buffer_set.write_buffer.bytes, password_message(b"static\0"));
    }

    #[test]
    fn password_required_without_password_or_password_fn() {
        let payloads = [
            auth_payload(3, &[]),
            auth_payload(5, &[0, 0, 0, 0]),
            sasl_payload(&["SCRAM-SHA-256"]),
        ];
        for payload in payloads {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &payload,
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    Error::ClientSideAuth(ClientSideAuthError::CredentialNotProvided("Password"))
                ),
                "{err}"
            );
        }
    }

    #[cfg(not(feature = "auth-gss"))]
    #[test]
    fn gss_and_sspi_unsupported_without_auth_gss() {
        for code in [7, 9] {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(code, &[]),
            )
            .unwrap_err();
            assert!(matches!(err, Error::IncompatibleServer(_)), "{err}");
            assert!(buffer_set.write_buffer.bytes.is_empty());
        }
    }

    #[cfg(feature = "auth-gss")]
    #[test]
    fn gss_and_sspi_require_host() {
        for code in [7, 9] {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(code, &[]),
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::InvalidOpts(message) if message.contains("Host name required")),
                "{err}"
            );
            assert!(buffer_set.write_buffer.bytes.is_empty());
            assert!(machine.gss_client.is_none());
        }
    }

    #[cfg(feature = "auth-gss")]
    #[test]
    fn gss_and_sspi_hand_token_creation_to_driver() {
        for code in [7, 9] {
            let options = Opts {
                host: "db.example.test".into(),
                ..Opts::default()
            };
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(code, &[]),
            )
            .unwrap();
            assert!(matches!(action, StartupAction::GssStep), "{action:?}");
            assert!(buffer_set.write_buffer.bytes.is_empty());

            let err = machine.step(&mut buffer_set).unwrap_err();
            assert!(matches!(err, Error::ProtocolBug(_)), "{err}");

            let gss_step = machine.take_gss_step().unwrap();
            assert!(gss_step.server_token.is_none());
            assert!(machine.take_gss_step().is_err());
        }
    }

    fn oauth_initial_response_message(token: &str) -> Vec<u8> {
        oauth_message_with_auth(&format!("Bearer {token}"))
    }

    fn oauth_message_with_auth(auth: &str) -> Vec<u8> {
        let initial_response = format!("n,,\x01auth={auth}\x01\x01");
        let mut body = b"OAUTHBEARER\0".to_vec();
        body.extend_from_slice(&(initial_response.len() as i32).to_be_bytes());
        body.extend_from_slice(initial_response.as_bytes());
        password_message(&body)
    }

    fn error_response_payload(code: &str, message: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        for (field, value) in [
            (b'S', "FATAL"),
            (b'V', "FATAL"),
            (b'C', code),
            (b'M', message),
        ] {
            payload.push(field);
            payload.extend_from_slice(value.as_bytes());
            payload.push(0);
        }
        payload.push(0);
        payload
    }

    fn recording_discovery_fn() -> (
        Arc<std::sync::Mutex<Vec<String>>>,
        Arc<dyn Fn(&str) + Send + Sync>,
    ) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&calls);
        let discovery_fn: Arc<dyn Fn(&str) + Send + Sync> =
            Arc::new(move |json: &str| recorder.lock().unwrap().push(json.to_string()));
        (calls, discovery_fn)
    }

    const OAUTH_ERROR_JSON: &str = r#"{"status":"invalid_token","openid-configuration":"https://issuer.example/.well-known/openid-configuration","scope":"openid"}"#;

    fn oauth_rejected_machine<'a>(
        options: &'a Opts,
        buffer_set: &mut BufferSet,
        error_json: &[u8],
    ) -> (ConnectionStateMachine<'a>, Result<StartupAction>) {
        let mut machine = auth_machine(options);
        feed(
            &mut machine,
            buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        )
        .unwrap();
        assert_eq!(machine.state, State::OauthInProgress);
        let action = feed(
            &mut machine,
            buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(11, error_json),
        );
        (machine, action)
    }

    #[test]
    fn oauth_bearer_token_sent_and_accepted() {
        let (discovery_calls, discovery_fn) = recording_discovery_fn();
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("token-abc.def_ghi".into()))),
            oauth_discovery_fn: Some(discovery_fn),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(
            buffer_set.write_buffer.bytes,
            oauth_initial_response_message("token-abc.def_ghi")
        );
        assert_eq!(machine.state, State::OauthInProgress);
        assert!(machine.scram_client.is_none());

        assert_eq!(machine.state, State::OauthInProgress);

        let ok_action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(0, &[]),
        );
        assert!(matches!(ok_action, Ok(StartupAction::ReadMessage)));
        assert_eq!(machine.state, State::WaitingReady);
        assert!(discovery_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn oauth_bearer_rejection_calls_discovery_fn_and_fails_on_error_response() {
        let (discovery_calls, discovery_fn) = recording_discovery_fn();
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("expired".into()))),
            oauth_discovery_fn: Some(discovery_fn),
            ..Opts::default()
        };
        let mut buffer_set = BufferSet::new();
        let (mut machine, action) =
            oauth_rejected_machine(&options, &mut buffer_set, OAUTH_ERROR_JSON.as_bytes());
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(buffer_set.write_buffer.bytes, password_message(b"\x01"));
        assert_eq!(machine.state, State::OauthFailed);
        assert_eq!(*discovery_calls.lock().unwrap(), vec![OAUTH_ERROR_JSON]);

        assert_eq!(machine.state, State::OauthFailed);

        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::ERROR_RESPONSE,
            &error_response_payload("28000", "OAuth bearer authentication failed"),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::Server(server) if server.sqlstate_code() == "28000"
                && server.message() == "OAuth bearer authentication failed"),
            "{err}"
        );
        assert_eq!(discovery_calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn oauth_bearer_rejection_without_discovery_fn() {
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("expired".into()))),
            ..Opts::default()
        };
        for error_json in [OAUTH_ERROR_JSON.as_bytes(), b"", b"{}"] {
            let mut buffer_set = BufferSet::new();
            let (mut machine, action) =
                oauth_rejected_machine(&options, &mut buffer_set, error_json);
            assert!(matches!(action, Ok(StartupAction::ReadMessage)));
            assert_eq!(buffer_set.write_buffer.bytes, password_message(b"\x01"));
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::ERROR_RESPONSE,
                &error_response_payload("28000", "rejected"),
            )
            .unwrap_err();
            assert!(matches!(&err, Error::Server(_)), "{err}");
        }
    }

    #[test]
    fn oauth_bearer_rejection_refuses_authentication_ok() {
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("expired".into()))),
            ..Opts::default()
        };
        let mut buffer_set = BufferSet::new();
        let (mut machine, action) =
            oauth_rejected_machine(&options, &mut buffer_set, OAUTH_ERROR_JSON.as_bytes());
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(0, &[]),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::ProtocolBug(message) if message.contains("Expected ErrorResponse")),
            "{err}"
        );
        assert_ne!(machine.state, State::WaitingReady);
    }

    #[test]
    fn oauth_bearer_rejects_non_utf8_error_data() {
        let (discovery_calls, discovery_fn) = recording_discovery_fn();
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("tok".into()))),
            oauth_discovery_fn: Some(discovery_fn),
            ..Opts::default()
        };
        for error_json in [&b"\xff\xfe"[..], b"{\"status\":\"\xc3\x28\"}"] {
            let mut buffer_set = BufferSet::new();
            let (_, action) = oauth_rejected_machine(&options, &mut buffer_set, error_json);
            let err = action.unwrap_err();
            assert!(matches!(&err, Error::ProtocolBug(_)), "{err}");
        }
        assert!(discovery_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn oauth_bearer_token_fn_error_propagates() {
        let options = Opts {
            password: Some("static".into()),
            oauth_bearer_token_fn: Some(Arc::new(|| {
                Err(Error::Network(std::io::Error::other("issuer unreachable")))
            })),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::ClientSideAuth(ClientSideAuthError::CredentialCallback(source)) if source.to_string().contains("issuer unreachable")),
            "{err}"
        );
        assert!(buffer_set.write_buffer.bytes.is_empty());
    }

    #[test]
    fn oauth_bearer_token_fn_called_once_per_connection_attempt() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(move || {
                let call = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(format!("tok{call}").into())
            })),
            ..Opts::default()
        };

        for attempt in 0..2 {
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(&["OAUTHBEARER"]),
            )
            .unwrap();
            assert_eq!(
                buffer_set.write_buffer.bytes,
                oauth_initial_response_message(&format!("tok{attempt}"))
            );
            feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(0, &[]),
            )
            .unwrap();
            assert_eq!(machine.state, State::WaitingReady);
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), attempt + 1);
        }
    }

    #[test]
    fn oauth_discovery_requested_without_token_fn() {
        let (discovery_calls, discovery_fn) = recording_discovery_fn();
        let options = Opts {
            oauth_discovery_fn: Some(discovery_fn),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(buffer_set.write_buffer.bytes, oauth_message_with_auth(""));
        assert!(discovery_calls.lock().unwrap().is_empty());

        let rejected_action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &auth_payload(11, OAUTH_ERROR_JSON.as_bytes()),
        );
        assert!(matches!(rejected_action, Ok(StartupAction::ReadMessage)));
        assert_eq!(buffer_set.write_buffer.bytes, password_message(b"\x01"));
        assert_eq!(*discovery_calls.lock().unwrap(), [OAUTH_ERROR_JSON]);

        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::ERROR_RESPONSE,
            &error_response_payload("28000", "OAuth bearer authentication failed"),
        )
        .unwrap_err();
        assert!(matches!(err, Error::Server(_)), "{err}");
    }

    #[test]
    fn oauth_bearer_empty_token_sent_verbatim() {
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("".into()))),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(
            buffer_set.write_buffer.bytes,
            oauth_initial_response_message("")
        );
        assert_eq!(machine.state, State::OauthInProgress);
    }

    #[test]
    fn oauth_bearer_token_with_separator_byte_rejected() {
        let options = Opts {
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("abc\x01host=evil".into()))),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["OAUTHBEARER"]),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::InvalidOpts(message) if message == "0x01 byte in OAuth bearer token"),
            "{err}"
        );
        assert!(buffer_set.write_buffer.bytes.is_empty());
    }

    #[test]
    fn oauth_bearer_token_required_without_oauth_fn() {
        for options in [
            Opts::default(),
            Opts {
                password: Some("secret".into()),
                ..Opts::default()
            },
        ] {
            let mut machine = auth_machine(&options);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(&["OAUTHBEARER"]),
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    Error::ClientSideAuth(ClientSideAuthError::CredentialNotProvided(
                        "OAuth bearer token"
                    ))
                ),
                "{err}"
            );
            assert!(buffer_set.write_buffer.bytes.is_empty());
        }
    }

    #[test]
    fn oauth_bearer_token_fn_unused_when_only_scram_offered() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let options = Opts {
            password: Some("secret".into()),
            oauth_bearer_token_fn: Some(Arc::new(move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok("tok".into())
            })),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["SCRAM-SHA-256"]),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(machine.state, State::SaslInProgress);
        assert!(machine.scram_client.is_some());
        assert!(buffer_set.write_buffer.bytes[5..].starts_with(b"SCRAM-SHA-256\0"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    fn decode_base64(encoded: &str) -> Vec<u8> {
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap()
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    fn set_server_certificate(machine: &mut ConnectionStateMachine, encoded_certificate: &str) {
        let certificate =
            rustls::pki_types::CertificateDer::from(decode_base64(encoded_certificate));
        if let Some(tls_server_end_point) = crate::tls::tls_server_end_point(&certificate) {
            machine.set_tls_server_end_point(tls_server_end_point);
        }
    }

    #[cfg(not(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls")))]
    fn set_server_certificate(_machine: &mut ConnectionStateMachine, _encoded_certificate: &str) {}

    fn secret_password_opts() -> Opts {
        Opts {
            password: Some("secret".into()),
            ..Opts::default()
        }
    }

    fn start_sasl<'a>(
        options: &'a Opts,
        encoded_certificate: Option<&str>,
        mechanisms: &[&str],
    ) -> (ConnectionStateMachine<'a>, BufferSet) {
        let mut machine = auth_machine(options);
        if let Some(encoded_certificate) = encoded_certificate {
            set_server_certificate(&mut machine, encoded_certificate);
        }
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(mechanisms),
        );
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(machine.state, State::SaslInProgress);
        assert!(machine.scram_client.is_some());
        (machine, buffer_set)
    }

    fn sasl_initial_response(write_buffer: &[u8]) -> (String, String) {
        let (header, body) = write_buffer.split_at(5);
        assert_eq!(header[0], b'p');
        let message_length = i32::from_be_bytes(header[1..].try_into().unwrap());
        assert_eq!(message_length as usize, write_buffer.len() - 1);
        let mechanism_end = body.iter().position(|&byte| byte == 0).unwrap();
        let mechanism = std::str::from_utf8(&body[..mechanism_end]).unwrap();
        let rest = &body[mechanism_end + 1..];
        let response_length = i32::from_be_bytes(rest[..4].try_into().unwrap());
        let client_first = std::str::from_utf8(&rest[4..]).unwrap();
        assert_eq!(response_length as usize, client_first.len());
        (mechanism.to_string(), client_first.to_string())
    }

    #[test]
    fn sasl_without_server_certificate_uses_scram_without_channel_binding() {
        for mechanisms in [
            &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"][..],
            &["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS"],
            &["SCRAM-SHA-256"],
        ] {
            let options = secret_password_opts();
            let (_, buffer_set) = start_sasl(&options, None, mechanisms);
            let (mechanism, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
            assert_eq!(mechanism, "SCRAM-SHA-256");
            assert!(client_first.starts_with("n,,n=,r="), "{client_first}");
        }
    }

    #[test]
    fn sasl_continue_hands_scram_step_to_driver() {
        for iterations in [4095, 4096] {
            let options = secret_password_opts();
            let (mut machine, mut buffer_set) = start_sasl(&options, None, &["SCRAM-SHA-256"]);
            let (_, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
            let client_nonce = client_first.strip_prefix("n,,n=,r=").unwrap().to_string();

            assert!(matches!(
                machine.take_scram_step(),
                Err(Error::ProtocolBug(_))
            ));
            assert_eq!(machine.state, State::SaslInProgress);

            let server_first = format!("r={client_nonce}server,s=c2FsdA==,i={iterations}");
            let scram_action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(11, server_first.as_bytes()),
            )
            .unwrap();
            assert!(
                matches!(scram_action, StartupAction::ScramStep),
                "{scram_action:?}"
            );
            assert_eq!(machine.state, State::ScramStepPending);

            let step_err = machine.step(&mut buffer_set).unwrap_err();
            assert!(matches!(step_err, Error::ProtocolBug(_)), "{step_err}");
            assert_eq!(machine.state, State::ScramStepPending);

            let scram_step = machine.take_scram_step().ok().unwrap();
            assert!(matches!(
                machine.take_scram_step(),
                Err(Error::ProtocolBug(_))
            ));

            if iterations < 4096 {
                let run_err = scram_step.run().err().unwrap();
                assert!(
                    matches!(run_err, Error::ClientSideAuth(ClientSideAuthError::ScramIterationCount(count)) if count == iterations),
                    "{run_err}"
                );
                continue;
            }

            let finished_scram_step = scram_step.run().ok().unwrap();
            machine.finish_scram_step(finished_scram_step);
            let action = machine.step(&mut buffer_set).unwrap();
            assert!(matches!(action, StartupAction::ReadMessage), "{action:?}");
            assert_eq!(machine.state, State::WaitingServerFinal);
            assert_eq!(buffer_set.write_buffer.bytes[0], b'p');
            let client_final = std::str::from_utf8(&buffer_set.write_buffer.bytes[5..]).unwrap();
            assert!(
                client_final.starts_with(&format!("c=biws,r={client_nonce}server,p=")),
                "{client_final}"
            );

            assert!(matches!(
                machine.take_scram_step(),
                Err(Error::ProtocolBug(_))
            ));
        }
    }

    #[test]
    fn sasl_rejects_second_server_first() {
        let options = secret_password_opts();
        let (mut machine, mut buffer_set) = start_sasl(&options, None, &["SCRAM-SHA-256"]);
        let (_, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
        let client_nonce = client_first.strip_prefix("n,,n=,r=").unwrap();
        let server_first = format!("r={client_nonce}server,s=c2FsdA==,i=4096");
        assert!(matches!(
            feed_server_first(&mut machine, &mut buffer_set, &server_first),
            Ok(StartupAction::ReadMessage)
        ));

        let err = feed_server_first(&mut machine, &mut buffer_set, &server_first).unwrap_err();
        assert!(matches!(err, Error::ProtocolBug(_)), "{err}");
        assert_eq!(machine.state, State::WaitingServerFinal);
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn sasl_with_server_certificate_prefers_scram_plus() {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        for mechanisms in [
            &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"][..],
            &["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS"],
            &["SCRAM-SHA-256-PLUS"],
        ] {
            let options = secret_password_opts();
            let (_, buffer_set) = start_sasl(&options, Some(ECDSA_SHA256_CERTIFICATE), mechanisms);
            let (mechanism, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
            assert_eq!(mechanism, "SCRAM-SHA-256-PLUS");
            assert!(
                client_first.starts_with("p=tls-server-end-point,,n=,r="),
                "{client_first}"
            );
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn sasl_with_server_certificate_without_plus_offered_uses_unadvertised_channel_binding() {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        let options = secret_password_opts();
        let (_, buffer_set) =
            start_sasl(&options, Some(ECDSA_SHA256_CERTIFICATE), &["SCRAM-SHA-256"]);
        let (mechanism, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
        assert_eq!(mechanism, "SCRAM-SHA-256");
        assert!(client_first.starts_with("y,,n=,r="), "{client_first}");
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn sasl_with_unhashable_server_certificate_uses_scram_without_channel_binding() {
        use crate::tls::tests::ED25519_CERTIFICATE;

        for encoded_certificate in [ED25519_CERTIFICATE, "bm90IGEgY2VydGlmaWNhdGU="] {
            let options = secret_password_opts();
            let (_, buffer_set) = start_sasl(
                &options,
                Some(encoded_certificate),
                &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
            );
            let (mechanism, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
            assert_eq!(mechanism, "SCRAM-SHA-256");
            assert!(client_first.starts_with("n,,n=,r="), "{client_first}");
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn sasl_with_unhashable_server_certificate_rejects_plus_only() {
        use crate::tls::tests::ED25519_CERTIFICATE;

        let options = Opts {
            password: Some("secret".into()),
            ..Opts::default()
        };
        let mut machine = auth_machine(&options);
        set_server_certificate(&mut machine, ED25519_CERTIFICATE);
        let mut buffer_set = BufferSet::new();
        let err = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["SCRAM-SHA-256-PLUS"]),
        )
        .unwrap_err();
        assert!(
            matches!(&err, Error::IncompatibleServer(message) if message.contains("No supported SASL mechanism")),
            "{err}"
        );
        assert!(buffer_set.write_buffer.bytes.is_empty());
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn sasl_plus_client_final_binds_server_end_point() {
        use crate::tls::tests::{ECDSA_SHA256_CERTIFICATE, ECDSA_SHA256_END_POINT};

        let options = secret_password_opts();
        let (mut machine, mut buffer_set) = start_sasl(
            &options,
            Some(ECDSA_SHA256_CERTIFICATE),
            &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
        );
        let (_, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
        let client_nonce = client_first
            .strip_prefix("p=tls-server-end-point,,n=,r=")
            .unwrap();

        assert_eq!(machine.state, State::SaslInProgress);

        let server_first = format!("r={client_nonce}server,s=c2FsdA==,i=4096");
        let action = feed_server_first(&mut machine, &mut buffer_set, &server_first);
        assert!(matches!(action, Ok(StartupAction::ReadMessage)));
        assert_eq!(machine.state, State::WaitingServerFinal);

        assert_eq!(buffer_set.write_buffer.bytes[0], b'p');
        let client_final = std::str::from_utf8(&buffer_set.write_buffer.bytes[5..]).unwrap();
        let channel_binding = client_final
            .split(',')
            .next()
            .unwrap()
            .strip_prefix("c=")
            .unwrap();
        assert_eq!(
            decode_base64(channel_binding),
            [
                b"p=tls-server-end-point,,".as_slice(),
                &decode_base64(ECDSA_SHA256_END_POINT)
            ]
            .concat()
        );
        assert!(
            client_final.contains(&format!(",r={client_nonce}server,p=")),
            "{client_final}"
        );
    }

    const CHANNEL_BINDING_TLS_MODES: [TlsMode; 2] = [TlsMode::ChannelBinding, TlsMode::Hardened];

    fn tls_mode_opts(tls_mode: TlsMode) -> Opts {
        Opts {
            password: Some("secret".into()),
            oauth_bearer_token_fn: Some(Arc::new(|| Ok("token".into()))),
            tls_mode,
            ..Opts::default()
        }
    }

    fn tls_mode_auth_machine<'a>(
        options: &'a Opts,
        encoded_certificate: Option<&str>,
    ) -> ConnectionStateMachine<'a> {
        let mut machine = auth_machine(options);
        if let Some(encoded_certificate) = encoded_certificate {
            set_server_certificate(&mut machine, encoded_certificate);
        }
        machine
    }

    fn assert_channel_binding_error(
        machine: &ConnectionStateMachine,
        buffer_set: &BufferSet,
        result: Result<StartupAction>,
        expected: &str,
    ) {
        let err = result.unwrap_err();
        assert!(
            matches!(&err, Error::Tls(TlsError::ChannelBindingUnavailable(message)) if message.contains(expected)),
            "{err}"
        );
        assert!(buffer_set.write_buffer.bytes.is_empty());
        assert!(machine.scram_client.is_none());
        assert_eq!(machine.state, State::WaitingAuth);
    }

    #[test]
    fn channel_binding_rejects_non_sasl_authentication() {
        let payloads = [
            auth_payload(0, &[]),
            auth_payload(2, &[]),
            auth_payload(3, &[]),
            auth_payload(5, &[0x01, 0x02, 0x03, 0x04]),
            auth_payload(7, &[]),
            auth_payload(8, b"token"),
            auth_payload(9, &[]),
            auth_payload(11, b"r=nonce,s=c2FsdA==,i=4096"),
            auth_payload(12, b"v=c2lnbmF0dXJl"),
        ];
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for payload in &payloads {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, None);
                let mut buffer_set = BufferSet::new();
                let result = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    payload,
                );
                assert_channel_binding_error(
                    &machine,
                    &buffer_set,
                    result,
                    "Channel binding is required but the server requested",
                );
            }
        }
    }

    #[test]
    fn channel_binding_rejects_sasl_without_plus() {
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for mechanisms in [
                &[][..],
                &["SCRAM-SHA-256"],
                &["OAUTHBEARER"],
                &["SCRAM-SHA-256", "OAUTHBEARER"],
                &["scram-sha-256-plus", "SCRAM-SHA-256"],
                &[
                    "SCRAM-SHA-256-PLU",
                    "SCRAM-SHA-256-PLUS ",
                    "SCRAM-SHA-1-PLUS",
                ],
            ] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, None);
                let mut buffer_set = BufferSet::new();
                let result = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(mechanisms),
                );
                assert_channel_binding_error(
                    &machine,
                    &buffer_set,
                    result,
                    "server does not offer SCRAM-SHA-256-PLUS",
                );
            }
        }
    }

    #[test]
    fn channel_binding_rejects_plus_without_server_certificate() {
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for mechanisms in [
                &["SCRAM-SHA-256-PLUS"][..],
                &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
                &["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS", "OAUTHBEARER"],
            ] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, None);
                let mut buffer_set = BufferSet::new();
                let result = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(mechanisms),
                );
                assert_channel_binding_error(
                    &machine,
                    &buffer_set,
                    result,
                    "tls-server-end-point is undefined",
                );
            }
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_rejects_plus_with_unhashable_server_certificate() {
        use crate::tls::tests::ED25519_CERTIFICATE;

        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for encoded_certificate in [ED25519_CERTIFICATE, "bm90IGEgY2VydGlmaWNhdGU=", ""] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, Some(encoded_certificate));
                let mut buffer_set = BufferSet::new();
                let result = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(&["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"]),
                );
                assert_channel_binding_error(
                    &machine,
                    &buffer_set,
                    result,
                    "tls-server-end-point is undefined",
                );
            }
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_rejects_sasl_without_plus_even_with_server_certificate() {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for mechanisms in [&["SCRAM-SHA-256"][..], &["OAUTHBEARER"], &[]] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, Some(ECDSA_SHA256_CERTIFICATE));
                let mut buffer_set = BufferSet::new();
                let result = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(mechanisms),
                );
                assert_channel_binding_error(
                    &machine,
                    &buffer_set,
                    result,
                    "server does not offer SCRAM-SHA-256-PLUS",
                );
            }
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_starts_scram_plus_with_server_certificate() {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            for mechanisms in [
                &["SCRAM-SHA-256-PLUS"][..],
                &["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS"],
                &["OAUTHBEARER", "SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
            ] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, Some(ECDSA_SHA256_CERTIFICATE));
                let mut buffer_set = BufferSet::new();
                let action = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(mechanisms),
                );
                assert!(
                    matches!(action, Ok(StartupAction::ReadMessage)),
                    "{tls_mode:?}"
                );
                assert_eq!(machine.state, State::SaslInProgress);
                assert!(machine.scram_client.is_some());
                let (mechanism, client_first) =
                    sasl_initial_response(&buffer_set.write_buffer.bytes);
                assert_eq!(mechanism, "SCRAM-SHA-256-PLUS");
                assert!(
                    client_first.starts_with("p=tls-server-end-point,,n=,r="),
                    "{client_first}"
                );
                assert_eq!(machine.state, State::SaslInProgress);
            }
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    fn scram_plus_after_client_first(options: &Opts) -> (ConnectionStateMachine<'_>, BufferSet) {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        let mut machine = tls_mode_auth_machine(options, Some(ECDSA_SHA256_CERTIFICATE));
        let mut buffer_set = BufferSet::new();
        feed(
            &mut machine,
            &mut buffer_set,
            msg_type::AUTHENTICATION,
            &sasl_payload(&["SCRAM-SHA-256-PLUS"]),
        )
        .unwrap();
        assert_eq!(machine.state, State::SaslInProgress);
        (machine, buffer_set)
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    fn scram_plus_after_client_final(options: &Opts) -> (ConnectionStateMachine<'_>, BufferSet) {
        let (mut machine, mut buffer_set) = scram_plus_after_client_first(options);
        let (_, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
        let client_nonce = client_first
            .strip_prefix("p=tls-server-end-point,,n=,r=")
            .unwrap()
            .to_string();
        let server_first = format!("r={client_nonce}server,s=c2FsdA==,i=4096");
        assert!(matches!(
            feed_server_first(&mut machine, &mut buffer_set, &server_first),
            Ok(StartupAction::ReadMessage)
        ));
        assert_eq!(machine.state, State::WaitingServerFinal);
        (machine, buffer_set)
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_rejects_authentication_ok_after_client_first() {
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            let options = tls_mode_opts(tls_mode);
            let (mut machine, mut buffer_set) = scram_plus_after_client_first(&options);
            feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(0, &[]),
            )
            .unwrap_err();
            assert_ne!(machine.state, State::WaitingReady);
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_rejects_authentication_ok_after_client_final() {
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            let options = tls_mode_opts(tls_mode);
            let (mut machine, mut buffer_set) = scram_plus_after_client_final(&options);
            feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(0, &[]),
            )
            .unwrap_err();
            assert_ne!(machine.state, State::WaitingReady);
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_rejects_forged_server_final() {
        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            let options = tls_mode_opts(tls_mode);
            let (mut machine, mut buffer_set) = scram_plus_after_client_final(&options);
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(12, b"v=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    Error::ClientSideAuth(ClientSideAuthError::ServerSignature)
                ),
                "{err}"
            );
            assert_ne!(machine.state, State::WaitingReady);
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn channel_binding_requires_password_for_scram_plus() {
        use crate::tls::tests::ECDSA_SHA256_CERTIFICATE;

        for tls_mode in CHANNEL_BINDING_TLS_MODES {
            let options = Opts {
                tls_mode,
                ..Opts::default()
            };
            let mut machine = auth_machine(&options);
            set_server_certificate(&mut machine, ECDSA_SHA256_CERTIFICATE);
            let mut buffer_set = BufferSet::new();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(&["SCRAM-SHA-256-PLUS"]),
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    Error::ClientSideAuth(ClientSideAuthError::CredentialNotProvided("Password"))
                ),
                "{err}"
            );
            assert!(buffer_set.write_buffer.bytes.is_empty());
            assert!(machine.scram_client.is_none());
            assert_eq!(machine.state, State::WaitingAuth);
        }
    }

    #[test]
    fn non_channel_binding_tls_mode_accepts_authentication_ok() {
        for tls_mode in [TlsMode::Insecure, TlsMode::Pki] {
            let options = tls_mode_opts(tls_mode);
            let mut machine = tls_mode_auth_machine(&options, None);
            let mut buffer_set = BufferSet::new();
            let action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(0, &[]),
            );
            assert!(
                matches!(action, Ok(StartupAction::ReadMessage)),
                "{tls_mode:?}"
            );
            assert_eq!(machine.state, State::WaitingReady);
        }
    }

    #[test]
    fn non_channel_binding_tls_mode_accepts_password_authentication() {
        for tls_mode in [TlsMode::Insecure, TlsMode::Pki] {
            let options = tls_mode_opts(tls_mode);
            let mut cleartext_machine = tls_mode_auth_machine(&options, None);
            let mut cleartext_buffer_set = BufferSet::new();
            let cleartext_action = feed(
                &mut cleartext_machine,
                &mut cleartext_buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(3, &[]),
            );
            assert!(
                matches!(cleartext_action, Ok(StartupAction::ReadMessage)),
                "{tls_mode:?}"
            );
            assert_eq!(
                cleartext_buffer_set.write_buffer.bytes,
                password_message(b"secret\0")
            );

            let mut md5_machine = tls_mode_auth_machine(&options, None);
            let mut md5_buffer_set = BufferSet::new();
            let md5_action = feed(
                &mut md5_machine,
                &mut md5_buffer_set,
                msg_type::AUTHENTICATION,
                &auth_payload(5, &[0x01, 0x02, 0x03, 0x04]),
            );
            assert!(
                matches!(md5_action, Ok(StartupAction::ReadMessage)),
                "{tls_mode:?}"
            );
            assert_eq!(md5_machine.state, State::WaitingAuthResult);
        }
    }

    #[test]
    fn non_channel_binding_tls_mode_falls_back_to_scram_and_oauth() {
        for tls_mode in [TlsMode::Insecure, TlsMode::Pki] {
            for mechanisms in [
                &["SCRAM-SHA-256"][..],
                &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
            ] {
                let options = tls_mode_opts(tls_mode);
                let mut machine = tls_mode_auth_machine(&options, None);
                let mut buffer_set = BufferSet::new();
                let action = feed(
                    &mut machine,
                    &mut buffer_set,
                    msg_type::AUTHENTICATION,
                    &sasl_payload(mechanisms),
                );
                assert!(
                    matches!(action, Ok(StartupAction::ReadMessage)),
                    "{tls_mode:?}"
                );
                let (mechanism, client_first) =
                    sasl_initial_response(&buffer_set.write_buffer.bytes);
                assert_eq!(mechanism, "SCRAM-SHA-256");
                assert!(client_first.starts_with("n,,n=,r="), "{client_first}");
            }

            let options = tls_mode_opts(tls_mode);
            let mut machine = tls_mode_auth_machine(&options, None);
            let mut buffer_set = BufferSet::new();
            let action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(&["OAUTHBEARER"]),
            );
            assert!(
                matches!(action, Ok(StartupAction::ReadMessage)),
                "{tls_mode:?}"
            );
            assert_eq!(
                buffer_set.write_buffer.bytes,
                oauth_initial_response_message("token")
            );
            assert_eq!(machine.state, State::OauthInProgress);
        }
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[test]
    fn pki_keeps_channel_binding_preferences() {
        use crate::tls::tests::{ECDSA_SHA256_CERTIFICATE, ED25519_CERTIFICATE};

        for (encoded_certificate, mechanisms, expected_mechanism, expected_prefix) in [
            (
                ECDSA_SHA256_CERTIFICATE,
                &["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS"][..],
                "SCRAM-SHA-256-PLUS",
                "p=tls-server-end-point,,n=,r=",
            ),
            (
                ECDSA_SHA256_CERTIFICATE,
                &["SCRAM-SHA-256"],
                "SCRAM-SHA-256",
                "y,,n=,r=",
            ),
            (
                ED25519_CERTIFICATE,
                &["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"],
                "SCRAM-SHA-256",
                "n,,n=,r=",
            ),
        ] {
            let options = tls_mode_opts(TlsMode::Pki);
            let mut machine = tls_mode_auth_machine(&options, Some(encoded_certificate));
            let mut buffer_set = BufferSet::new();
            let action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::AUTHENTICATION,
                &sasl_payload(mechanisms),
            );
            assert!(matches!(action, Ok(StartupAction::ReadMessage)));
            let (mechanism, client_first) = sasl_initial_response(&buffer_set.write_buffer.bytes);
            assert_eq!(mechanism, expected_mechanism);
            assert!(client_first.starts_with(expected_prefix), "{client_first}");
        }
    }

    #[test]
    fn ready_for_query_rejects_invalid_status_byte() {
        for status in [0, b'i', b'X', 0xFF] {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            machine.state = State::WaitingReady;
            let err = feed(
                &mut machine,
                &mut BufferSet::new(),
                msg_type::READY_FOR_QUERY,
                &[status],
            )
            .unwrap_err();
            assert!(
                matches!(&err, Error::ProtocolBug(message) if message.starts_with("ReadyForQuery: invalid transaction status byte")),
                "{status}: {err}"
            );
            assert_ne!(machine.state, State::Finished);
        }
    }

    #[test]
    fn ready_for_query_idle_finishes_startup() {
        let options = Opts::default();
        let mut machine = auth_machine(&options);
        machine.state = State::WaitingReady;
        let action = feed(
            &mut machine,
            &mut BufferSet::new(),
            msg_type::READY_FOR_QUERY,
            b"I",
        );
        assert!(matches!(
            action,
            Ok(StartupAction::ReadyForQuery(TransactionStatus::Idle))
        ));
        assert_eq!(machine.state, State::Finished);
    }

    fn parameter_status_payload(name: &str, value: &str) -> Vec<u8> {
        let mut payload = name.as_bytes().to_vec();
        payload.push(0);
        payload.extend_from_slice(value.as_bytes());
        payload.push(0);
        payload
    }

    #[test]
    fn startup_parameter_status_accepts_iso_date_style_and_utf8_client_encoding() {
        let options = Opts::default();
        let mut machine = auth_machine(&options);
        machine.state = State::WaitingReady;
        let mut buffer_set = BufferSet::new();
        for (name, value) in [
            ("server_version", "16.2"),
            ("DateStyle", "ISO, DMY"),
            ("client_encoding", "UTF8"),
            ("DateStyle", "ISO, YMD"),
            ("client_encoding", "UNICODE"),
        ] {
            let action = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::PARAMETER_STATUS,
                &parameter_status_payload(name, value),
            );
            assert!(
                matches!(action, Ok(StartupAction::ReadMessage)),
                "{name}: {action:?}"
            );
            assert_eq!(machine.state, State::WaitingReady);
        }
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::READY_FOR_QUERY,
            b"I",
        );
        assert!(matches!(
            action,
            Ok(StartupAction::ReadyForQuery(TransactionStatus::Idle))
        ));
        assert_eq!(
            machine.take_server_params(),
            ReportedParameters {
                client_encoding: Some("UNICODE".to_owned()),
                date_style: Some("ISO, YMD".to_owned()),
                server_version: Some("16.2".to_owned()),
                ..ReportedParameters::default()
            }
        );
    }

    #[test]
    fn startup_accepts_notice_that_is_not_utf8() {
        let options = Opts::default();
        let mut machine = auth_machine(&options);
        machine.state = State::WaitingReady;
        let mut buffer_set = BufferSet::new();
        let action = feed(
            &mut machine,
            &mut buffer_set,
            msg_type::NOTICE_RESPONSE,
            b"S\xb0\xe6\xb0\xed\0VWARNING\0C01000\0M\xb5\xa5\xc0\xcc\xc5\xcd\0\0",
        );
        assert!(
            matches!(action, Ok(StartupAction::ReadMessage)),
            "{action:?}"
        );
        assert_eq!(machine.state, State::WaitingReady);
    }

    #[test]
    fn startup_error_that_is_not_utf8_keeps_sqlstate_code() {
        for state in [State::WaitingAuth, State::WaitingReady] {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            machine.state = state;
            let mut buffer_set = BufferSet::new();
            let error = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::ERROR_RESPONSE,
                b"S\xc4\xa1\xb8\xed\0VFATAL\0C53300\0M\xbf\xac\xb0\xe1\0\0",
            )
            .unwrap_err();
            assert_eq!(error.sqlstate_code(), Some("53300"));
            assert!(error.is_connection_broken());
        }
    }

    #[test]
    fn startup_parameter_status_rejects_unsupported_values() {
        for (name, value) in [
            ("DateStyle", "German, DMY"),
            ("DateStyle", "SQL, MDY"),
            ("DateStyle", "Postgres, MDY"),
            ("client_encoding", "LATIN1"),
            ("client_encoding", "SQL_ASCII"),
        ] {
            let options = Opts::default();
            let mut machine = auth_machine(&options);
            machine.state = State::WaitingReady;
            let mut buffer_set = BufferSet::new();
            feed(
                &mut machine,
                &mut buffer_set,
                msg_type::PARAMETER_STATUS,
                &parameter_status_payload("server_version", "16.2"),
            )
            .unwrap();
            let err = feed(
                &mut machine,
                &mut buffer_set,
                msg_type::PARAMETER_STATUS,
                &parameter_status_payload(name, value),
            )
            .unwrap_err();
            let expected = format!("{name} {value}");
            assert!(
                matches!(&err, Error::Unsupported(message) if *message == expected),
                "{name} {value}: {err:?}"
            );
            assert!(err.is_connection_broken());
            assert_ne!(machine.state, State::Finished);
            assert_eq!(
                machine.take_server_params(),
                ReportedParameters {
                    server_version: Some("16.2".to_owned()),
                    ..ReportedParameters::default()
                }
            );
        }
    }
}
