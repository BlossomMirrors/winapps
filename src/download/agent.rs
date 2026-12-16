use std::sync::LazyLock;
use std::time::Duration;

use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};
use ureq::{Agent, Error as HttpError};

use super::CONNECTIONS;

const USER_AGENT: &str = "WinApps";
const TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    let config = Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(TIMEOUT))
        .timeout_recv_response(Some(TIMEOUT))
        .max_idle_connections_per_host(CONNECTIONS)
        .build();
    Agent::with_parts(
        config,
        DefaultConnector::new().chain(IdleTimeout),
        DefaultResolver::default(),
    )
});

// ureq only has timeouts for whole phases, so every single wait for data is capped here.
#[derive(Debug)]
struct IdleTimeout;

impl Connector<Box<dyn Transport>> for IdleTimeout {
    type Out = Idle;

    fn connect(
        &self,
        _: &ConnectionDetails,
        chained: Option<Box<dyn Transport>>,
    ) -> Result<Option<Idle>, HttpError> {
        Ok(chained.map(Idle))
    }
}

#[derive(Debug)]
struct Idle(Box<dyn Transport>);

impl Transport for Idle {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.0.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), HttpError> {
        self.0.transmit_output(amount, idle(timeout))
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, HttpError> {
        self.0.await_input(idle(timeout))
    }

    fn is_open(&mut self) -> bool {
        self.0.is_open()
    }

    fn is_tls(&self) -> bool {
        self.0.is_tls()
    }
}

fn idle(timeout: NextTimeout) -> NextTimeout {
    NextTimeout {
        after: timeout.after.min(TIMEOUT.into()),
        reason: timeout.reason,
    }
}
