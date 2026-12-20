//! Lab fixture: print what the native layer sees, and prove it started nothing to find out.
//!
//! Read-only by construction — it calls `Adapters::list`, `list_tcp_listeners`, `default_route`,
//! `ServiceState::query` and the process snapshot, and writes nothing at all. The last two lines are the
//! point of the exercise: the count of processes this probe created is 0, and no shell was involved.

use le_core::win::{adapter, listeners, process, route, service};

fn main() {
    let mut exit = 0u8;

    match adapter::list() {
        Ok(adapters) => {
            println!("adapters: {}", adapters.len());
            for item in &adapters {
                println!(
                    "  if{:<3} up={:<5} wifi={:<5} {:>18}/{:<2} gw={:<15} name={} | desc={}",
                    item.if_index,
                    item.is_up,
                    item.is_wireless,
                    item.ipv4.map_or_else(|| "-".to_string(), |ip| ip.to_string()),
                    item.prefix_len,
                    item.gateway.map_or_else(|| "-".to_string(), |ip| ip.to_string()),
                    item.name,
                    item.description
                );
            }
            match adapter::hotspot() {
                Ok(Some(hotspot)) => println!("hotspot adapter: {} (192.168.137.0/24)", hotspot.name),
                Ok(None) => println!("hotspot adapter: none (no 192.168.137.x address)"),
                Err(err) => {
                    println!("hotspot probe failed: {err}");
                    exit = 1;
                }
            }
        }
        Err(err) => {
            println!("adapter enumeration failed: {err}");
            exit = 1;
        }
    }

    match listeners::list_tcp_listeners() {
        Ok(items) => {
            println!("\nlistening sockets: {} (pinned order: 11808, 9090, 8899, then ascending)", items.len());
            for item in items.iter().take(25) {
                println!(
                    "  {:<22} pid={:<6} {:<28} {}",
                    format!("{}:{}", item.address, item.port),
                    item.pid,
                    item.process.clone().unwrap_or_else(|| "-".to_string()),
                    if item.is_wildcard() { "wildcard" } else { "" }
                );
            }
            if items.len() > 25 {
                println!("  ... {} more", items.len() - 25);
            }
            let ports = listeners::listening_ports().unwrap_or_default();
            for pinned in listeners::PINNED_PORTS {
                println!(
                    "  pinned {pinned}: {}",
                    if ports.contains(&pinned) { "listening" } else { "not listening" }
                );
            }
        }
        Err(err) => {
            println!("listener enumeration failed: {err}");
            exit = 1;
        }
    }

    match route::default_route() {
        Ok(Some(route)) => println!(
            "\ndefault route: ifIndex={} gateway={} prefix=/{}\nknown adapter: {}",
            route.interface_index,
            route.gateway,
            route.prefix_len,
            adapter::by_index(route.interface_index)
                .ok()
                .flatten()
                .map(|a| a.name)
                .unwrap_or_else(|| "unknown".to_string())
        ),
        Ok(None) => println!("\ndefault route: none"),
        Err(err) => {
            println!("\ndefault route read failed: {err}");
            exit = 1;
        }
    }

    match service::query("LocalEgress") {
        Ok(state) => println!("service LocalEgress: {state}"),
        Err(err) => println!("service query failed: {err}"),
    }

    // The evidence that matters: this process created no children, so nothing here shelled out.
    let children = process::child_process_count(std::process::id()).unwrap_or(usize::MAX);
    println!("child processes created by this probe: {children}");
    if children != 0 {
        exit = 1;
    }
    std::process::exit(i32::from(exit));
}
