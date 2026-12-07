use ureq::config::Config;
use ureq::http::uri::Scheme;
use ureq::tls::TlsProvider;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    ConnectionDetails, Connector, DefaultConnector, RustlsConnector, TcpConnector, Transport,
};
use ureq::{Agent, Error};

const ENCRYPTED_INPUT_BUFFER_BYTES: usize = 16 * 1024;

pub(super) fn agent(config: Config) -> Agent {
    if config.proxy().is_some() || config.tls_config().provider() != TlsProvider::Rustls {
        return config.into();
    }

    // Rustls can read an encrypted record in several reads. The outer
    // transport still needs its full buffer to assemble HTTP framing.
    let tcp_config = Config::builder()
        .proxy(None)
        .no_delay(config.no_delay())
        .input_buffer_size(ENCRYPTED_INPUT_BUFFER_BYTES)
        .output_buffer_size(config.output_buffer_size())
        .build();
    let connector = DirectHttpsConnector {
        tcp_config,
        tcp: TcpConnector::default(),
        tls: RustlsConnector::default(),
    };
    Agent::with_parts(config, connector, DefaultResolver::default())
}

#[derive(Debug)]
struct DirectHttpsConnector {
    tcp_config: Config,
    tcp: TcpConnector,
    tls: RustlsConnector,
}

impl Connector for DirectHttpsConnector {
    type Out = Box<dyn Transport>;

    fn connect(
        &self,
        details: &ConnectionDetails<'_>,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, Error> {
        if details.uri.scheme() != Some(&Scheme::HTTPS) {
            return DefaultConnector::default().connect(details, chained);
        }
        let tcp_details = ConnectionDetails {
            uri: details.uri,
            addrs: details.addrs.clone(),
            config: &self.tcp_config,
            request_level: details.request_level,
            resolver: details.resolver,
            now: details.now,
            timeout: details.timeout,
            current_time: details.current_time.clone(),
            run_connector: details.run_connector.clone(),
            register_shutdown: details.register_shutdown.clone(),
        };
        let tcp = self.tcp.connect(&tcp_details, chained)?;
        Ok(self.tls.connect(details, tcp)?.map(Transport::boxed))
    }
}
