// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#include "chrome/browser/oxbow/shields.h"

#include <dlfcn.h>
#include <inttypes.h>
#include <stdint.h>

#include <optional>
#include <string>
#include <utility>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/self_deleting.h"
#include "base/strings/stringprintf.h"
#include "extensions/common/constants.h"
#include "extensions/common/oxbow_constants.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "mojo/public/cpp/system/data_pipe.h"
#include "net/base/isolation_info.h"
#include "net/base/net_errors.h"
#include "net/http/http_response_headers.h"
#include "net/http/http_util.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/self_deleting_url_loader_factory.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/cpp/url_loader_factory_builder.h"
#include "services/network/public/mojom/fetch_api.mojom-shared.h"
#include "services/network/public/mojom/url_loader.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "url/origin.h"

namespace oxbow {

namespace {

// Exported by liboxbow_shields.so, which is crates/shields-android. The app
// loads the same library from Java to open Shields and to show its panel.
using BlocksFunction = bool (*)(const char* url,
                                const char* page_url,
                                const char* kind,
                                const char* method);

using CountsFunction = void (*)(uint64_t* total, uint64_t* session);

// The new tab page asks this address for the numbers it shows. It is answered
// here and never reaches the network.
constexpr char kStateUrl[] = "https://shields.oxbow.internal/state";

void* GetFunction(const char* name) {
  static void* const library = [] {
    void* handle = dlopen("liboxbow_shields.so", RTLD_NOW);
    LOG_IF(ERROR, !handle) << "Shields is off: " << dlerror();
    return handle;
  }();
  return library ? dlsym(library, name) : nullptr;
}

BlocksFunction GetBlocksFunction() {
  static const auto blocks =
      reinterpret_cast<BlocksFunction>(GetFunction("oxbow_shields_blocks"));
  return blocks;
}

void SendState(mojo::PendingRemote<network::mojom::URLLoaderClient> client) {
  static const auto counts =
      reinterpret_cast<CountsFunction>(GetFunction("oxbow_shields_counts"));
  uint64_t total = 0;
  uint64_t session = 0;
  if (counts) {
    counts(&total, &session);
  }
  const std::string body =
      base::StringPrintf("{\"total\":%" PRIu64 ",\"session\":%" PRIu64 "}",
                         total, session);

  mojo::Remote<network::mojom::URLLoaderClient> remote(std::move(client));
  mojo::ScopedDataPipeProducerHandle producer;
  mojo::ScopedDataPipeConsumerHandle consumer;
  // The answer is far smaller than the pipe, so it fits in one go.
  if (mojo::CreateDataPipe(nullptr, producer, consumer) != MOJO_RESULT_OK ||
      producer->WriteAllData(base::as_byte_span(body)) != MOJO_RESULT_OK) {
    remote->OnComplete(network::URLLoaderCompletionStatus(
        net::ERR_INSUFFICIENT_RESOURCES));
    return;
  }
  producer.reset();
  auto head = network::mojom::URLResponseHead::New();
  head->headers = base::MakeRefCounted<net::HttpResponseHeaders>(
      net::HttpUtil::AssembleRawHeaders(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n"));
  head->mime_type = "application/json";
  head->response_type = network::mojom::FetchResponseType::kCors;
  remote->OnReceiveResponse(std::move(head), std::move(consumer), std::nullopt);
  remote->OnComplete(network::URLLoaderCompletionStatus(net::OK));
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
      bool is_new_tab_page,
      base::SelfDeletingPassKey key)
      : network::SelfDeletingURLLoaderFactory(std::move(receiver), key),
        target_(std::move(target)),
        page_url_(std::move(page_url)),
        blocks_(blocks),
        is_new_tab_page_(is_new_tab_page) {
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
    if (is_new_tab_page_) {
      if (request.url == kStateUrl) {
        SendState(std::move(client));
        return;
      }
    } else if (blocks_(request.url.spec().c_str(), page_url_.c_str(),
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
  const bool is_new_tab_page_;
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
  if (!page) {
    return;
  }
  const bool is_new_tab_page =
      page->scheme() == extensions::kExtensionScheme &&
      page->host() == extension_misc::kOxbowNewTabExtensionId;
  if (!is_new_tab_page && !page->GetURL().SchemeIsHTTPOrHTTPS()) {
    return;
  }
  const BlocksFunction blocks = GetBlocksFunction();
  if (!is_new_tab_page && !blocks) {
    return;
  }
  auto [receiver, target] = factory_builder.Append();
  base::MakeSelfDeleting<ShieldsURLLoaderFactory>(
      std::move(receiver), std::move(target), page->GetURL().spec(), blocks,
      is_new_tab_page);
}

}  // namespace oxbow
