// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#include "chrome/browser/oxbow/shields.h"

#include <dlfcn.h>

#include <optional>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/self_deleting.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/isolation_info.h"
#include "net/base/net_errors.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/self_deleting_url_loader_factory.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/cpp/url_loader_factory_builder.h"
#include "services/network/public/mojom/fetch_api.mojom-shared.h"
#include "services/network/public/mojom/url_loader.mojom.h"
#include "url/origin.h"

namespace oxbow {

namespace {

// Exported by liboxbow_shields.so, which is crates/shields-android. The app
// loads the same library from Java to open Shields and to show its panel.
using BlocksFunction = bool (*)(const char* url,
                                const char* page_url,
                                const char* kind,
                                const char* method);

BlocksFunction GetBlocksFunction() {
  static const BlocksFunction blocks = [] {
    void* library = dlopen("liboxbow_shields.so", RTLD_NOW);
    if (!library) {
      LOG(ERROR) << "Shields is off: " << dlerror();
      return static_cast<BlocksFunction>(nullptr);
    }
    return reinterpret_cast<BlocksFunction>(
        dlsym(library, "oxbow_shields_blocks"));
  }();
  return blocks;
}

// The names filter lists use for kinds of requests.
const char* GetKind(const network::ResourceRequest& request) {
  using network::mojom::RequestDestination;
  switch (request.destination) {
    case RequestDestination::kDocument:
      return "document";
    case RequestDestination::kFrame:
    case RequestDestination::kIframe:
    case RequestDestination::kFencedframe:
      return "subdocument";
    case RequestDestination::kScript:
    case RequestDestination::kWorker:
    case RequestDestination::kSharedWorker:
    case RequestDestination::kServiceWorker:
    case RequestDestination::kAudioWorklet:
    case RequestDestination::kPaintWorklet:
      return "script";
    case RequestDestination::kStyle:
      return "stylesheet";
    case RequestDestination::kImage:
      return "image";
    case RequestDestination::kFont:
      return "font";
    case RequestDestination::kAudio:
    case RequestDestination::kVideo:
    case RequestDestination::kTrack:
      return "media";
    case RequestDestination::kEmbed:
    case RequestDestination::kObject:
      return "object";
    case RequestDestination::kEmpty:
      return request.keepalive ? "ping" : "xmlhttprequest";
    default:
      return "other";
  }
}

class ShieldsURLLoaderFactory : public network::SelfDeletingURLLoaderFactory {
 public:
  ShieldsURLLoaderFactory(
      mojo::PendingReceiver<network::mojom::URLLoaderFactory> receiver,
      mojo::PendingRemote<network::mojom::URLLoaderFactory> target,
      std::string page_url,
      BlocksFunction blocks,
      base::SelfDeletingPassKey key)
      : network::SelfDeletingURLLoaderFactory(std::move(receiver), key),
        target_(std::move(target)),
        page_url_(std::move(page_url)),
        blocks_(blocks) {
    target_.set_disconnect_handler(
        base::BindOnce(&ShieldsURLLoaderFactory::DisconnectReceiversAndDestroy,
                       base::Unretained(this)));
  }

 private:
  ~ShieldsURLLoaderFactory() override = default;

  // network::mojom::URLLoaderFactory:
  void CreateLoaderAndStart(
      mojo::PendingReceiver<network::mojom::URLLoader> loader,
      int32_t request_id,
      uint32_t options,
      const network::ResourceRequest& request,
      mojo::PendingRemote<network::mojom::URLLoaderClient> client,
      const net::MutableNetworkTrafficAnnotationTag& traffic_annotation)
      override {
    if (blocks_(request.url.spec().c_str(), page_url_.c_str(),
                GetKind(request), request.method.c_str())) {
      mojo::Remote<network::mojom::URLLoaderClient>(std::move(client))
          ->OnComplete(
              network::URLLoaderCompletionStatus(net::ERR_BLOCKED_BY_CLIENT));
      return;
    }
    target_->CreateLoaderAndStart(std::move(loader), request_id, options,
                                  request, std::move(client),
                                  traffic_annotation);
  }

  mojo::Remote<network::mojom::URLLoaderFactory> target_;
  const std::string page_url_;
  const BlocksFunction blocks_;
};

}  // namespace

void MaybeProxyForShields(
    content::ContentBrowserClient::URLLoaderFactoryType type,
    const net::IsolationInfo& isolation_info,
    network::URLLoaderFactoryBuilder& factory_builder) {
  using Type = content::ContentBrowserClient::URLLoaderFactoryType;
  // What the user or the browser asks for by itself is not judged.
  if (type == Type::kDownload || type == Type::kDevTools) {
    return;
  }
  // The site in the tab, also for requests from the frames in it.
  const std::optional<url::Origin>& page = isolation_info.top_frame_origin();
  if (!page || !page->GetURL().SchemeIsHTTPOrHTTPS()) {
    return;
  }
  const BlocksFunction blocks = GetBlocksFunction();
  if (!blocks) {
    return;
  }
  auto [receiver, target] = factory_builder.Append();
  base::MakeSelfDeleting<ShieldsURLLoaderFactory>(
      std::move(receiver), std::move(target), page->GetURL().spec(), blocks);
}

}  // namespace oxbow
