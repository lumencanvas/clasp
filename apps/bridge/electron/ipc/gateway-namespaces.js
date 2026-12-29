// Gateways keep to namespaces of their own, as the relay's bridge host
// does (clasp-bridge-host namespaces.rs). A gateway publishes its device's
// values under its namespace and takes a write there as one for the
// device, so two on one router in one namespace would each take the
// other's readings as writes: a device whose writes are on would write
// the other's values into its own PLC.

const { isIndustrial } = require('./industrial');
const { namespaceOf } = require('./connection-io');

const typeOf = (config) => config.type || config.protocol;

/**
 * Why `config` cannot start beside `running` (the configs of the bridges
 * running now), or null when it can: a gateway on the same router already
 * publishes in its namespace.
 */
function namespaceTaken(config, running) {
  if (!isIndustrial(typeOf(config))) return null;
  const mine = namespaceOf(config);
  const other = running.find((o) =>
    o && o.id !== config.id && isIndustrial(typeOf(o)) &&
    (o.routerId || '') === (config.routerId || '') && namespaceOf(o) === mine);
  if (!other) return null;
  const name = (c) => c.name || c.id;
  return `"${name(other)}" publishes in ${mine} already: give "${name(config)}" an address prefix of its own, such as ${mine}/${String(config.id || 'two').replace(/[^a-z0-9_-]/gi, '-').toLowerCase()}`;
}

module.exports = { namespaceTaken };
