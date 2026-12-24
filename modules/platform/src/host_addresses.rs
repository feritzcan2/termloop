//! The addresses this computer has on its networks.

use std::net::Ipv4Addr;

/// Every IPv4 address of an interface, loopback left out. `None` when the
/// system did not say. Empty on Windows, where containers run in a machine of
/// their own that reaches this one on a private address only.
pub fn host_ipv4_addresses() -> Option<Vec<Ipv4Addr>> {
    #[cfg(unix)]
    {
        let mut first = std::ptr::null_mut();
        // SAFETY: `getifaddrs` fills the pointer it is given or fails.
        #[allow(unsafe_code)]
        let answer = unsafe { libc::getifaddrs(&mut first) };
        if answer != 0 {
            return None;
        }
        let mut addresses = vec![];
        let mut next = first;
        while !next.is_null() {
            // SAFETY: the list is valid until it is freed below.
            #[allow(unsafe_code)]
            let entry = unsafe { &*next };
            next = entry.ifa_next;
            // SAFETY: an address that is present has a family, and one of
            // this family is a `sockaddr_in`.
            #[allow(unsafe_code)]
            let address = unsafe {
                if entry.ifa_addr.is_null()
                    || i32::from((*entry.ifa_addr).sa_family) != libc::AF_INET
                {
                    continue;
                }
                std::ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in>())
            };
            let address = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
            if !address.is_loopback() && !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        // SAFETY: the list came from `getifaddrs` and is freed once.
        #[allow(unsafe_code)]
        unsafe {
            libc::freeifaddrs(first)
        };
        Some(addresses)
    }
    #[cfg(not(unix))]
    {
        Some(vec![])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_is_never_among_them() {
        let addresses = super::host_ipv4_addresses().unwrap();
        assert!(addresses.iter().all(|address| !address.is_loopback()));
    }
}
