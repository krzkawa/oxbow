// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef CHROME_BROWSER_OXBOW_SHIELDS_H_
#define CHROME_BROWSER_OXBOW_SHIELDS_H_

#include "content/public/browser/content_browser_client.h"

namespace net {
class IsolationInfo;
}

namespace network {
class URLLoaderFactoryBuilder;
}

namespace oxbow {

// Lets Shields decide about the requests that go through `factory_builder`.
void MaybeProxyForShields(
    content::ContentBrowserClient::URLLoaderFactoryType type,
    const net::IsolationInfo& isolation_info,
    network::URLLoaderFactoryBuilder& factory_builder);

}  // namespace oxbow

#endif  // CHROME_BROWSER_OXBOW_SHIELDS_H_
