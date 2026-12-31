#import <Foundation/Foundation.h>
#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>
#import <ServiceManagement/ServiceManagement.h>
#include <stdbool.h>
#include <stdint.h>

@interface MailGridNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation MailGridNotificationDelegate

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions options))completionHandler {
    (void)center;
    (void)notification;
    completionHandler(UNNotificationPresentationOptionBanner |
                      UNNotificationPresentationOptionSound |
                      UNNotificationPresentationOptionList);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    (void)center;
    (void)response;
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp activateIgnoringOtherApps:YES];
        for (NSWindow *win in [NSApp windows]) {
            if ([win canBecomeMainWindow]) {
                [win makeKeyAndOrderFront:nil];
            }
        }
    });
    completionHandler();
}

@end

static MailGridNotificationDelegate *g_delegate = nil;
static int g_last_notify_auth = 0; // 0 = unknown/ok, 1 = denied

static BOOL has_valid_bundle(void) {
    NSString *bid = [[NSBundle mainBundle] bundleIdentifier];
    return bid != nil && bid.length > 0;
}

void mailgrid_macos_notify_setup(void) {
    if (!has_valid_bundle()) return;
    @try {
        static dispatch_once_t onceToken;
        dispatch_once(&onceToken, ^{
            g_delegate = [[MailGridNotificationDelegate alloc] init];
            UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
            center.delegate = g_delegate;
        });
    } @catch (NSException *ex) {
        (void)ex;
    }
}

// Returns: 0 = delivered/queued, 1 = denied by user in System Settings, -1 = unavailable/unbundled
int mailgrid_macos_notify_send(const char *title_c, const char *subtitle_c, const char *body_c) {
    if (!has_valid_bundle()) return -1;
    @try {
        mailgrid_macos_notify_setup();
        NSString *title = title_c ? [NSString stringWithUTF8String:title_c] : @"Mail Grid";
        NSString *subtitle = subtitle_c ? [NSString stringWithUTF8String:subtitle_c] : @"";
        NSString *body = body_c ? [NSString stringWithUTF8String:body_c] : @"";

        UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
        UNAuthorizationOptions opts = UNAuthorizationOptionAlert | UNAuthorizationOptionSound | UNAuthorizationOptionBadge;

        [center requestAuthorizationWithOptions:opts completionHandler:^(BOOL granted, NSError * _Nullable error) {
            (void)error;
            if (!granted) {
                g_last_notify_auth = 1;
                return;
            }
            g_last_notify_auth = 0;
            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = title ?: @"Mail Grid";
            if (subtitle.length > 0) {
                content.subtitle = subtitle;
            }
            content.body = body ?: @"";
            content.sound = [UNNotificationSound defaultSound];

            NSString *reqId = [[NSUUID UUID] UUIDString];
            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:reqId
                                                                                  content:content
                                                                                  trigger:nil];
            [center addNotificationRequest:request withCompletionHandler:^(NSError * _Nullable addErr) {
                (void)addErr;
            }];
        }];
        return g_last_notify_auth;
    } @catch (NSException *ex) {
        (void)ex;
        return -1;
    }
}

int mailgrid_macos_notify_auth_status(void) {
    return g_last_notify_auth;
}

void mailgrid_macos_set_badge(int64_t count) {
    if (!has_valid_bundle()) return;
    @try {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (count <= 0) {
                [[NSApp dockTile] setBadgeLabel:nil];
            } else if (count > 99) {
                [[NSApp dockTile] setBadgeLabel:@"99+"];
            } else {
                [[NSApp dockTile] setBadgeLabel:[NSString stringWithFormat:@"%lld", count]];
            }
        });
    } @catch (NSException *ex) {
        (void)ex;
    }
}

// SMAppService status codes:
// 0 = enabled, 1 = requiresApproval, 2 = notRegistered, -1 = notFound/unavailable
int mailgrid_macos_get_login_item_status(void) {
    if (!has_valid_bundle()) return -1;
    if (@available(macOS 13.0, *)) {
        @try {
            SMAppServiceStatus st = [[SMAppService mainAppService] status];
            switch (st) {
                case SMAppServiceStatusEnabled: return 0;
                case SMAppServiceStatusRequiresApproval: return 1;
                case SMAppServiceStatusNotRegistered: return 2;
                default: return -1;
            }
        } @catch (NSException *ex) {
            (void)ex;
            return -1;
        }
    }
    return -1;
}

int mailgrid_macos_set_login_item(bool enabled) {
    if (!has_valid_bundle()) return -1;
    if (@available(macOS 13.0, *)) {
        @try {
            SMAppService *svc = [SMAppService mainAppService];
            NSError *err = nil;
            BOOL ok = enabled ? [svc registerAndReturnError:&err] : [svc unregisterAndReturnError:&err];
            (void)ok;
            return mailgrid_macos_get_login_item_status();
        } @catch (NSException *ex) {
            (void)ex;
            return -1;
        }
    }
    return -1;
}
