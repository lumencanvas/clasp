//! What each connection of a scenario does.

use crate::scenario::{Kind, Scenario};

#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    /// Sends to `address` at the scenario's rate and reads what it is sent
    /// (ACKs for SETs). With `pattern`, also subscribes and checks what it
    /// hears from the others (a room member).
    Publisher {
        id: u32,
        address: String,
        pattern: Option<String>,
    },
    /// Subscribes to `pattern`; a slow one never reads after that.
    Subscriber { pattern: String, slow: bool },
    /// Connects, subscribes to `pattern` if any, and stays idle.
    Idle { pattern: Option<String> },
}

impl Role {
    pub fn is_reading_subscriber(&self) -> bool {
        match self {
            Role::Subscriber { slow, .. } => !slow,
            Role::Publisher { pattern, .. } => pattern.is_some(),
            Role::Idle { .. } => false,
        }
    }
}

/// Whether subscriber `i` of `n` is slow: `fraction` of them, spread
/// evenly.
fn is_slow(i: usize, fraction: f64) -> bool {
    (((i + 1) as f64) * fraction).floor() > ((i as f64) * fraction).floor()
}

/// One role per connection, in the order they connect.
pub fn roles(s: &Scenario) -> Vec<Role> {
    let p = &s.address_prefix;
    let n = s.connections;
    match s.kind {
        Kind::Idle | Kind::ReconnectStorm => (0..n)
            .map(|i| Role::Idle {
                pattern: s.subscribe.then(|| format!("{p}/idle/{i}")),
            })
            .collect(),
        Kind::Fanout => {
            let topic = format!("{p}/fanout/topic");
            let mut roles: Vec<Role> = (0..n)
                .map(|i| Role::Subscriber {
                    pattern: topic.clone(),
                    slow: is_slow(i, s.slow_fraction),
                })
                .collect();
            // The publisher connects last, once every subscriber is in.
            roles.push(Role::Publisher {
                id: 0,
                address: topic,
                pattern: None,
            });
            roles
        }
        Kind::Fanin => {
            let mut roles = vec![Role::Subscriber {
                pattern: format!("{p}/fanin/*"),
                slow: false,
            }];
            roles.extend((0..n).map(|i| Role::Publisher {
                id: i as u32,
                address: format!("{p}/fanin/{i}"),
                pattern: None,
            }));
            roles
        }
        Kind::Rooms => (0..n)
            .map(|i| {
                let room = i / s.room_size;
                if is_slow(i, s.slow_fraction) {
                    Role::Subscriber {
                        pattern: format!("{p}/rooms/{room}/*"),
                        slow: true,
                    }
                } else {
                    Role::Publisher {
                        id: i as u32,
                        address: format!("{p}/rooms/{room}/{i}"),
                        pattern: Some(format!("{p}/rooms/{room}/*")),
                    }
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fraction_of_subscribers_is_slow_and_spread_out() {
        let slow: Vec<usize> = (0..10).filter(|&i| is_slow(i, 0.2)).collect();
        assert_eq!(slow.len(), 2);
        assert!(slow[1] - slow[0] >= 4);
        assert!((0..10).all(|i| !is_slow(i, 0.0)));
        assert!((0..10).all(|i| is_slow(i, 1.0)));
    }

    #[test]
    fn each_kind_has_its_shape() {
        let mut s = Scenario::example(Kind::Fanout);
        s.connections = 4;
        let r = roles(&s);
        assert_eq!(r.len(), 5);
        assert!(matches!(r[4], Role::Publisher { .. }));

        s.kind = Kind::Fanin;
        let r = roles(&s);
        assert_eq!(r.len(), 5);
        assert!(matches!(&r[0], Role::Subscriber { pattern, .. } if pattern == "/bench/fanin/*"));

        s.kind = Kind::Rooms;
        s.room_size = 2;
        let r = roles(&s);
        assert_eq!(r.len(), 4);
        assert!(
            matches!(&r[3], Role::Publisher { address, pattern: Some(p), .. }
                if address == "/bench/rooms/1/3" && p == "/bench/rooms/1/*")
        );
    }
}
